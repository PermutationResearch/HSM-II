-- Private, append-only checkpoint journal for Task 12 resume.
--
-- Full checkpoint records (which may contain tool arguments) are encrypted by
-- the application before insertion. `public_metadata` is intentionally
-- redacted and is not a replay source. There is no HTTP/Console read surface.

CREATE TABLE company_tool_cycle_journal_heads (
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    run_id UUID NOT NULL,
    cycle_session_id TEXT NOT NULL,
    cycle_turn BIGINT NOT NULL,
    next_sequence BIGINT NOT NULL DEFAULT 0,
    PRIMARY KEY (company_id, run_id, cycle_session_id, cycle_turn),
    CONSTRAINT company_tool_cycle_journal_heads_session_chk
        CHECK (char_length(btrim(cycle_session_id)) BETWEEN 1 AND 256),
    CONSTRAINT company_tool_cycle_journal_heads_turn_chk CHECK (cycle_turn >= 0),
    CONSTRAINT company_tool_cycle_journal_heads_run_tenant_fk
        FOREIGN KEY (company_id, run_id)
        REFERENCES agent_runs(company_id, id) ON DELETE CASCADE
);

CREATE TABLE company_tool_cycle_checkpoints (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,
    run_id UUID NOT NULL,
    task_id UUID,
    cycle_session_id TEXT NOT NULL,
    cycle_turn BIGINT NOT NULL,
    sequence BIGINT NOT NULL,
    record_kind TEXT NOT NULL,
    record_digest CHAR(64) NOT NULL,
    public_metadata JSONB NOT NULL DEFAULT '{}'::jsonb,
    encrypted_record TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT company_tool_cycle_checkpoints_session_chk
        CHECK (char_length(btrim(cycle_session_id)) BETWEEN 1 AND 256),
    CONSTRAINT company_tool_cycle_checkpoints_turn_chk CHECK (cycle_turn >= 0),
    CONSTRAINT company_tool_cycle_checkpoints_sequence_chk CHECK (sequence >= 0),
    CONSTRAINT company_tool_cycle_checkpoints_kind_chk
        CHECK (record_kind IN ('user_turn','assistant_tool_call','tool_claim','tool_result','provider_request_start','provider_finish')),
    CONSTRAINT company_tool_cycle_checkpoints_digest_chk CHECK (record_digest ~ '^[0-9a-f]{64}$'),
    CONSTRAINT company_tool_cycle_checkpoints_encrypted_chk CHECK (encrypted_record ~ '^enc:v2:'),
    CONSTRAINT company_tool_cycle_checkpoints_metadata_object_chk CHECK (jsonb_typeof(public_metadata) = 'object'),
    CONSTRAINT company_tool_cycle_checkpoints_run_tenant_fk
        FOREIGN KEY (company_id, run_id) REFERENCES agent_runs(company_id, id) ON DELETE CASCADE,
    CONSTRAINT company_tool_cycle_checkpoints_task_tenant_fk
        FOREIGN KEY (company_id, task_id) REFERENCES tasks(company_id, id) ON DELETE SET NULL,
    CONSTRAINT company_tool_cycle_checkpoints_run_task_fk
        FOREIGN KEY (company_id, task_id, run_id)
        REFERENCES agent_runs(company_id, task_id, id) ON DELETE CASCADE,
    CONSTRAINT company_tool_cycle_checkpoints_tenant_run_fk
        FOREIGN KEY (company_id, run_id, cycle_session_id, cycle_turn)
        REFERENCES company_tool_cycle_journal_heads(company_id, run_id, cycle_session_id, cycle_turn)
        ON DELETE CASCADE,
    CONSTRAINT company_tool_cycle_checkpoints_sequence_uq
        UNIQUE (company_id, run_id, cycle_session_id, cycle_turn, sequence),
    CONSTRAINT company_tool_cycle_checkpoints_digest_uq
        UNIQUE (company_id, run_id, cycle_session_id, cycle_turn, record_digest)
);

CREATE INDEX idx_company_tool_cycle_checkpoints_load
    ON company_tool_cycle_checkpoints(company_id, run_id, cycle_session_id, cycle_turn, sequence);

CREATE OR REPLACE FUNCTION company_tool_cycle_checkpoints_append_only() RETURNS trigger AS $$
BEGIN
    RAISE EXCEPTION 'tool-cycle checkpoints are append-only';
END $$ LANGUAGE plpgsql;

CREATE TRIGGER company_tool_cycle_checkpoints_no_update
    BEFORE UPDATE OR DELETE ON company_tool_cycle_checkpoints
    FOR EACH ROW EXECUTE FUNCTION company_tool_cycle_checkpoints_append_only();
