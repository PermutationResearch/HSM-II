-- Separate AgentChat input intake from model execution.
-- The task/run/event ledgers remain authoritative; these rows are the
-- conversation-runtime projection consumed by an explicit obtain operation.

CREATE TABLE IF NOT EXISTS agent_chat_inputs (
    id              UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id      UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    thread_id       UUID NOT NULL REFERENCES chat_threads(id) ON DELETE CASCADE,
    actor           TEXT NOT NULL,
    kind            TEXT NOT NULL,
    content         TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    state           TEXT NOT NULL DEFAULT 'pending',
    claim_run_id    UUID,
    claimed_at      TIMESTAMPTZ,
    consumed_at     TIMESTAMPTZ,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT agent_chat_inputs_kind_chk CHECK
      (kind IN ('user','tool','webhook','timer','context')),
    CONSTRAINT agent_chat_inputs_state_chk CHECK
      (state IN ('pending','claimed','consumed')),
    CONSTRAINT agent_chat_inputs_content_chk CHECK (btrim(content) <> ''),
    CONSTRAINT agent_chat_inputs_idempotency_chk CHECK (btrim(idempotency_key) <> ''),
    CONSTRAINT agent_chat_inputs_claim_shape_chk CHECK (
      (state = 'pending' AND claim_run_id IS NULL AND claimed_at IS NULL AND consumed_at IS NULL)
      OR (state = 'claimed' AND claim_run_id IS NOT NULL AND claimed_at IS NOT NULL AND consumed_at IS NULL)
      OR (state = 'consumed' AND claim_run_id IS NOT NULL AND consumed_at IS NOT NULL)
    )
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_agent_chat_inputs_idempotency
  ON agent_chat_inputs(company_id, idempotency_key);
CREATE INDEX IF NOT EXISTS idx_agent_chat_inputs_pending
  ON agent_chat_inputs(company_id, thread_id, state, created_at, id);

CREATE TABLE IF NOT EXISTS agent_chat_turn_claims (
    id          UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id  UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    thread_id   UUID NOT NULL REFERENCES chat_threads(id) ON DELETE CASCADE,
    run_id      UUID NOT NULL,
    expires_at  TIMESTAMPTZ NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT uq_agent_chat_turn_claim_thread UNIQUE(company_id, thread_id)
);

CREATE INDEX IF NOT EXISTS idx_agent_chat_turn_claims_expiry
  ON agent_chat_turn_claims(expires_at);

-- The Company OS runtime owns intake and lease transitions.  Keep the
-- conversation projection out of PUBLIC, and expose only the read/write
-- surface needed by each database lane.
REVOKE ALL ON agent_chat_inputs, agent_chat_turn_claims FROM PUBLIC;
DO $do$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT, UPDATE ON agent_chat_inputs TO hsm_company_runtime;
        GRANT SELECT, INSERT, DELETE ON agent_chat_turn_claims TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON agent_chat_inputs, agent_chat_turn_claims TO hsm_company_readonly;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_reconciler') THEN
        GRANT SELECT ON agent_chat_inputs, agent_chat_turn_claims TO hsm_company_reconciler;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT ALL ON agent_chat_inputs, agent_chat_turn_claims TO hsm_admin;
    END IF;
END
$do$;

COMMENT ON TABLE agent_chat_inputs IS
  'Conversation-runtime input projection; task, run, and governance ledgers remain authoritative.';
COMMENT ON TABLE agent_chat_turn_claims IS
  'Expiring per-thread obtain lease preventing concurrent AgentChat response turns.';
