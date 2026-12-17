-- Durable Compact & Continue transaction for filesystem-backed dialogue stores.
-- PostgreSQL owns authorization, idempotency, claim fencing, and receipts;
-- the dialogue sidecars remain canonical conversation storage.

CREATE TABLE public.company_dialogue_continuations (
    operation_id UUID PRIMARY KEY,
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    source_session_id TEXT NOT NULL,
    target_session_id TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    source_active_leaf_id UUID NOT NULL,
    source_chain_head TEXT NOT NULL,
    compaction_event_id UUID NOT NULL,
    source_event_ids UUID[] NOT NULL,
    summary TEXT NOT NULL,
    loss_report TEXT NOT NULL DEFAULT '',
    compaction_payload_hash TEXT NOT NULL,
    authority_actor TEXT NOT NULL,
    governance JSONB NOT NULL,
    state TEXT NOT NULL DEFAULT 'prepared',
    state_version BIGINT NOT NULL DEFAULT 1,
    claimed_by TEXT,
    claim_token_digest TEXT,
    claim_generation BIGINT NOT NULL DEFAULT 0,
    claim_expires_at TIMESTAMPTZ,
    target_chain_head TEXT,
    latest_receipt_id UUID NOT NULL,
    last_error TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    committed_at TIMESTAMPTZ,
    CONSTRAINT company_dialogue_continuations_session_chk CHECK (
        btrim(source_session_id) <> '' AND char_length(source_session_id) <= 96
        AND btrim(target_session_id) <> '' AND char_length(target_session_id) <= 96
        AND source_session_id <> target_session_id
    ),
    CONSTRAINT company_dialogue_continuations_idempotency_chk CHECK (
        btrim(idempotency_key) <> '' AND char_length(idempotency_key) <= 256
    ),
    CONSTRAINT company_dialogue_continuations_hash_chk CHECK (
        source_chain_head ~ '^[0-9a-f]{64}$'
        AND compaction_payload_hash ~ '^[0-9a-f]{64}$'
        AND (target_chain_head IS NULL OR target_chain_head ~ '^[0-9a-f]{64}$')
    ),
    CONSTRAINT company_dialogue_continuations_text_chk CHECK (
        octet_length(summary) BETWEEN 1 AND 65536
        AND octet_length(loss_report) <= 16384
        AND cardinality(source_event_ids) > 0
        AND btrim(authority_actor) <> '' AND char_length(authority_actor) <= 256
    ),
    CONSTRAINT company_dialogue_continuations_state_chk CHECK (
        state IN ('prepared','claimed','committing','committed',
                  'reconciliation_required','aborted')
        AND state_version > 0 AND claim_generation >= 0
    ),
    CONSTRAINT company_dialogue_continuations_claim_chk CHECK (
        (claim_generation = 0 AND claimed_by IS NULL
            AND claim_token_digest IS NULL AND claim_expires_at IS NULL)
        OR
        (claim_generation > 0 AND btrim(claimed_by) <> ''
            AND claim_token_digest ~ '^[0-9a-f]{64}$'
            AND claim_expires_at IS NOT NULL)
    ),
    CONSTRAINT company_dialogue_continuations_terminal_chk CHECK (
        (state = 'committed' AND target_chain_head IS NOT NULL AND committed_at IS NOT NULL)
        OR (state <> 'committed' AND target_chain_head IS NULL AND committed_at IS NULL)
    ),
    CONSTRAINT company_dialogue_continuations_receipt_fk
        FOREIGN KEY(company_id, latest_receipt_id)
        REFERENCES public.governance_events_stored(company_id, id) ON DELETE RESTRICT,
    CONSTRAINT company_dialogue_continuations_idempotency_uq
        UNIQUE(company_id, idempotency_key),
    CONSTRAINT company_dialogue_continuations_target_uq
        UNIQUE(company_id, target_session_id),
    CONSTRAINT company_dialogue_continuations_compaction_event_uq
        UNIQUE(company_id, compaction_event_id)
);

CREATE INDEX company_dialogue_continuations_recovery_idx
    ON public.company_dialogue_continuations(company_id, state, updated_at)
    WHERE state IN ('prepared','claimed','committing','reconciliation_required');

CREATE OR REPLACE FUNCTION public.company_dialogue_continuation_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
DECLARE
    expected_action TEXT;
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'dialogue continuation operations cannot be deleted';
    ELSIF TG_OP = 'INSERT' THEN
        IF NEW.state <> 'prepared' OR NEW.state_version <> 1
           OR NEW.claim_generation <> 0 THEN
            RAISE EXCEPTION 'dialogue continuation must begin prepared at version 1';
        END IF;
    ELSE
        IF ROW(
            NEW.operation_id, NEW.company_id, NEW.source_session_id,
            NEW.target_session_id, NEW.idempotency_key,
            NEW.source_active_leaf_id, NEW.source_chain_head,
            NEW.compaction_event_id, NEW.source_event_ids,
            NEW.summary, NEW.loss_report, NEW.compaction_payload_hash,
            NEW.authority_actor, NEW.governance, NEW.created_at
        ) IS DISTINCT FROM ROW(
            OLD.operation_id, OLD.company_id, OLD.source_session_id,
            OLD.target_session_id, OLD.idempotency_key,
            OLD.source_active_leaf_id, OLD.source_chain_head,
            OLD.compaction_event_id, OLD.source_event_ids,
            OLD.summary, OLD.loss_report, OLD.compaction_payload_hash,
            OLD.authority_actor, OLD.governance, OLD.created_at
        ) THEN
            RAISE EXCEPTION 'dialogue continuation prepared identity is immutable';
        END IF;
        IF NEW.state_version <> OLD.state_version + 1
           OR NEW.latest_receipt_id = OLD.latest_receipt_id THEN
            RAISE EXCEPTION 'dialogue continuation transition requires next version and receipt';
        END IF;
        IF NOT (
            (OLD.state = 'prepared' AND NEW.state IN (
                'claimed','reconciliation_required','aborted'))
            OR (OLD.state = 'claimed' AND NEW.state IN (
                'claimed','committing','reconciliation_required','aborted'))
            OR (OLD.state = 'committing' AND NEW.state IN (
                'committing','committed','reconciliation_required'))
        ) THEN
            RAISE EXCEPTION 'invalid dialogue continuation transition % -> %',
                OLD.state, NEW.state;
        END IF;
        IF OLD.state = NEW.state AND OLD.state IN ('claimed','committing') THEN
            IF OLD.claim_expires_at >= clock_timestamp()
               OR NEW.claim_generation <> OLD.claim_generation + 1 THEN
                RAISE EXCEPTION 'dialogue continuation reclaim requires expired next generation';
            END IF;
        ELSIF NEW.claim_generation <> OLD.claim_generation
              AND NOT (OLD.state = 'prepared' AND NEW.state = 'claimed'
                       AND NEW.claim_generation = 1) THEN
            RAISE EXCEPTION 'dialogue continuation claim generation changed outside claim';
        END IF;
    END IF;

    expected_action := 'authored_dialogue_compact_continue_' || NEW.state;
    IF NOT EXISTS (
        SELECT 1
          FROM public.governance_events_stored receipt
         WHERE receipt.company_id = NEW.company_id
           AND receipt.id = NEW.latest_receipt_id
           AND receipt.actor = NEW.authority_actor
           AND receipt.origin = 'system'
           AND receipt.action = expected_action
           AND receipt.subject_type = 'dialogue_continuation'
           AND receipt.subject_id = NEW.operation_id::text
           AND receipt.payload ->> 'operation_id' = NEW.operation_id::text
           AND receipt.payload ->> 'source_session_id' = NEW.source_session_id
           AND receipt.payload ->> 'target_session_id' = NEW.target_session_id
           AND receipt.payload ->> 'source_active_leaf_id' = NEW.source_active_leaf_id::text
           AND receipt.payload ->> 'source_chain_head' = NEW.source_chain_head
           AND receipt.payload ->> 'compaction_event_id' = NEW.compaction_event_id::text
           AND receipt.payload ->> 'compaction_payload_hash' = NEW.compaction_payload_hash
           AND receipt.payload ->> 'state' = NEW.state
           AND receipt.payload ->> 'state_version' = NEW.state_version::text
    ) THEN
        RAISE EXCEPTION 'dialogue continuation requires exact immutable governance receipt';
    END IF;
    NEW.updated_at := clock_timestamp();
    RETURN NEW;
END;
$$;

CREATE TRIGGER company_dialogue_continuation_guard_trg
BEFORE INSERT OR UPDATE OR DELETE ON public.company_dialogue_continuations
FOR EACH ROW EXECUTE FUNCTION public.company_dialogue_continuation_guard();

ALTER TABLE public.company_dialogue_continuations ENABLE ROW LEVEL SECURITY;
ALTER TABLE public.company_dialogue_continuations FORCE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_dialogue_continuations
    USING (company_id = public.app_current_company_id())
    WITH CHECK (company_id = public.app_current_company_id());

REVOKE ALL ON public.company_dialogue_continuations FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_dialogue_continuation_guard() FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT, UPDATE ON public.company_dialogue_continuations
            TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_dialogue_continuations
            TO hsm_company_readonly;
    END IF;
END;
$$;

COMMENT ON TABLE public.company_dialogue_continuations IS
    'Company-scoped durable prepare/claim/commit/recovery ledger for Compact & Continue dialogue forks.';
