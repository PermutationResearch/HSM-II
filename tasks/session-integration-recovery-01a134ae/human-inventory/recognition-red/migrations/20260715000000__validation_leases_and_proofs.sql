-- Proof-aware validation broker storage (runtime program Phase A, Task 2).
--
-- Three bounded surfaces with distinct lifetimes:
--   * company_validation_keys    — mutable per-(company, proof_key) coordination
--   * company_validation_attempts — append-only attempt history
--   * company_validation_proofs   — append-only, reusable terminal proof
--
-- Invariants enforced here:
--   * Tenant binding is composite: a task/run from another company cannot be
--     attached (composite FKs to tasks(company_id,id) / agent_runs(company_id,id)).
--   * Exactly one current coordination row per (company_id, proof_key)
--     (PRIMARY KEY).
--   * A mutable key never serves as proof by itself: reusable proof lives only in
--     company_validation_proofs, which is append-only and requires a passed
--     attempt plus non-empty artifact evidence.

-- Composite-unique target needed for agent_runs tenant FKs (tasks already has
-- uq_tasks_company_id_id from governance_security_integrity).
CREATE UNIQUE INDEX IF NOT EXISTS uq_agent_runs_company_id_id
    ON agent_runs (company_id, id);

-- ── Coordination keys ────────────────────────────────────────────────────
CREATE TABLE IF NOT EXISTS company_validation_keys (
    company_id          UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    proof_key           TEXT NOT NULL,
    status              TEXT NOT NULL DEFAULT 'idle',
    claimed_by          TEXT,
    lease_expires_at    TIMESTAMPTZ,
    claim_generation    BIGINT NOT NULL DEFAULT 0,
    cancel_requested_at TIMESTAMPTZ,
    heartbeat_at        TIMESTAMPTZ,
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (company_id, proof_key),
    CONSTRAINT company_validation_keys_proof_key_nonempty
        CHECK (btrim(proof_key) <> ''),
    CONSTRAINT company_validation_keys_status_chk
        CHECK (status IN ('idle', 'claimed', 'expired')),
    -- A live claim must name its owner and lease; an idle/expired key must not.
    CONSTRAINT company_validation_keys_claim_shape_chk CHECK (
        (status = 'claimed' AND claimed_by IS NOT NULL AND lease_expires_at IS NOT NULL)
        OR (status <> 'claimed')
    )
);

-- ── Attempt history (append-only in practice; state transitions to terminal) ─
CREATE TABLE IF NOT EXISTS company_validation_attempts (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    proof_key         TEXT NOT NULL,
    task_id           UUID,
    run_id            UUID,
    region_id         TEXT,
    claim_generation  BIGINT NOT NULL,
    canonical_request JSONB NOT NULL,
    state             TEXT NOT NULL DEFAULT 'running',
    exit_code         INTEGER,
    failure_class     TEXT,
    started_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    finished_at       TIMESTAMPTZ,
    CONSTRAINT company_validation_attempts_state_chk
        CHECK (state IN ('running', 'passed', 'failed', 'cancelled', 'timed_out')),
    -- Composite-unique so proofs can bind (company_id, attempt_id) to the tenant.
    CONSTRAINT uq_company_validation_attempts_company_id
        UNIQUE (company_id, id),
    -- Coordination-key tenant FK.
    CONSTRAINT company_validation_attempts_key_fk
        FOREIGN KEY (company_id, proof_key)
        REFERENCES company_validation_keys (company_id, proof_key) ON DELETE CASCADE,
    -- Cross-company task/run attachment is impossible: composite tenant FKs.
    CONSTRAINT company_validation_attempts_task_tenant_fk
        FOREIGN KEY (company_id, task_id)
        REFERENCES tasks (company_id, id) ON DELETE SET NULL,
    CONSTRAINT company_validation_attempts_run_tenant_fk
        FOREIGN KEY (company_id, run_id)
        REFERENCES agent_runs (company_id, id) ON DELETE SET NULL
);

CREATE INDEX IF NOT EXISTS idx_company_validation_attempts_key
    ON company_validation_attempts (company_id, proof_key, started_at DESC);

-- ── Reusable terminal proof (append-only) ────────────────────────────────
CREATE TABLE IF NOT EXISTS company_validation_proofs (
    id                      UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id              UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    proof_key               TEXT NOT NULL,
    attempt_id              UUID NOT NULL,
    outcome                 TEXT NOT NULL,
    input_fingerprint       TEXT NOT NULL,
    command_fingerprint     TEXT NOT NULL,
    environment_fingerprint TEXT NOT NULL,
    policy_fingerprint      TEXT NOT NULL,
    validator_version       TEXT NOT NULL,
    output_digest           TEXT NOT NULL,
    artifacts               JSONB NOT NULL,
    reusable                BOOLEAN NOT NULL DEFAULT TRUE,
    reusable_until          TIMESTAMPTZ,
    source_task_id          UUID,
    source_run_id           UUID,
    created_at              TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- Only a passed attempt yields proof.
    CONSTRAINT company_validation_proofs_outcome_chk
        CHECK (outcome = 'passed'),
    -- Reusable proof requires non-empty artifact evidence.
    CONSTRAINT company_validation_proofs_artifacts_nonempty CHECK (
        jsonb_typeof(artifacts) = 'array' AND jsonb_array_length(artifacts) > 0
    ),
    CONSTRAINT company_validation_proofs_fingerprints_nonempty CHECK (
        btrim(input_fingerprint) <> ''
        AND btrim(command_fingerprint) <> ''
        AND btrim(environment_fingerprint) <> ''
        AND btrim(policy_fingerprint) <> ''
        AND btrim(validator_version) <> ''
        AND btrim(output_digest) <> ''
    ),
    -- Bind proof to its attempt within the same tenant.
    CONSTRAINT company_validation_proofs_attempt_tenant_fk
        FOREIGN KEY (company_id, attempt_id)
        REFERENCES company_validation_attempts (company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_validation_proofs_key_fk
        FOREIGN KEY (company_id, proof_key)
        REFERENCES company_validation_keys (company_id, proof_key) ON DELETE CASCADE,
    CONSTRAINT company_validation_proofs_source_task_tenant_fk
        FOREIGN KEY (company_id, source_task_id)
        REFERENCES tasks (company_id, id) ON DELETE SET NULL,
    CONSTRAINT company_validation_proofs_source_run_tenant_fk
        FOREIGN KEY (company_id, source_run_id)
        REFERENCES agent_runs (company_id, id) ON DELETE SET NULL
);

CREATE INDEX IF NOT EXISTS idx_company_validation_proofs_key
    ON company_validation_proofs (company_id, proof_key, created_at DESC);

-- Reusable proof must reference an attempt that actually passed. Enforced by a
-- trigger because it crosses rows (proof -> attempt.state).
CREATE OR REPLACE FUNCTION company_validation_proofs_require_passed_attempt()
RETURNS TRIGGER AS $$
DECLARE
    attempt_state TEXT;
BEGIN
    SELECT state INTO attempt_state
    FROM company_validation_attempts
    WHERE id = NEW.attempt_id AND company_id = NEW.company_id;

    IF attempt_state IS NULL THEN
        RAISE EXCEPTION
            'validation proof references unknown attempt % for company %',
            NEW.attempt_id, NEW.company_id;
    END IF;
    IF attempt_state <> 'passed' THEN
        RAISE EXCEPTION
            'validation proof requires a passed attempt, but attempt % is %',
            NEW.attempt_id, attempt_state;
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_company_validation_proofs_require_passed_attempt
    ON company_validation_proofs;
CREATE TRIGGER trg_company_validation_proofs_require_passed_attempt
    BEFORE INSERT ON company_validation_proofs
    FOR EACH ROW
    EXECUTE FUNCTION company_validation_proofs_require_passed_attempt();

-- Append-only protection: proofs are immutable once written.
CREATE OR REPLACE FUNCTION company_validation_proofs_block_mutation()
RETURNS TRIGGER AS $$
BEGIN
    RAISE EXCEPTION 'company_validation_proofs is append-only; % is not permitted', TG_OP;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_company_validation_proofs_block_mutation
    ON company_validation_proofs;
CREATE TRIGGER trg_company_validation_proofs_block_mutation
    BEFORE UPDATE OR DELETE ON company_validation_proofs
    FOR EACH ROW
    EXECUTE FUNCTION company_validation_proofs_block_mutation();

-- ── Drift guard: refuse to proceed if the coordination key or append-only
-- protections do not match their required exact definitions. ───────────────
DO $$
BEGIN
    -- The single-claimant coordination key must be the composite primary key.
    IF NOT EXISTS (
        SELECT 1
        FROM pg_constraint
        WHERE conrelid = 'company_validation_keys'::regclass
          AND contype = 'p'
          AND conkey = ARRAY[
              (SELECT attnum FROM pg_attribute
               WHERE attrelid = 'company_validation_keys'::regclass AND attname = 'company_id'),
              (SELECT attnum FROM pg_attribute
               WHERE attrelid = 'company_validation_keys'::regclass AND attname = 'proof_key')
          ]::smallint[]
    ) THEN
        RAISE EXCEPTION
            'company_validation_keys is missing its (company_id, proof_key) primary coordination key';
    END IF;

    -- Append-only + passed-attempt triggers must exist on the proofs table.
    IF NOT EXISTS (
        SELECT 1 FROM pg_trigger
        WHERE tgrelid = 'company_validation_proofs'::regclass
          AND tgname = 'trg_company_validation_proofs_block_mutation'
    ) THEN
        RAISE EXCEPTION 'company_validation_proofs append-only trigger is missing';
    END IF;
    IF NOT EXISTS (
        SELECT 1 FROM pg_trigger
        WHERE tgrelid = 'company_validation_proofs'::regclass
          AND tgname = 'trg_company_validation_proofs_require_passed_attempt'
    ) THEN
        RAISE EXCEPTION 'company_validation_proofs passed-attempt trigger is missing';
    END IF;
END;
$$;
