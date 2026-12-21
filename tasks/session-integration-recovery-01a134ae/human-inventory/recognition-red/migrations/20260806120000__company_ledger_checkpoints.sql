-- Signed checkpoints over the dialogue hash chain (bead
-- hsm-collab-layer-trustworthy-core-eoqe.1, item 4).
--
-- Per-entry signatures answer "who authored this entry" and nothing else. They
-- cannot detect a ledger that DROPS entries: an attacker able to rewrite the
-- store simply removes the signed rows, and what remains still verifies
-- perfectly. Detecting that requires committing to the chain's state over time,
-- which is what Certificate Transparency's Signed Tree Head does (RFC 6962) and
-- what the tamper-evident-logging literature separates from entry authorship
-- (Crosby & Wallach, USENIX Security 2009).
--
-- `dialogue_store` already maintains a previous-frame hash chain, so a
-- checkpoint is cheap: sign (stream, chain head, event count, previous
-- checkpoint head) and store it.
--
-- What a checkpoint chain actually detects:
--
--   * TRUNCATION — a later checkpoint reporting fewer events than an earlier
--     one. Enforced here by a monotonicity trigger, not left to the caller.
--   * EQUIVOCATION / FORKING — two checkpoints at the same event_count with
--     different chain heads, i.e. the store showed different histories. The
--     unique index on (company_id, stream_key, event_count) makes recording the
--     second one fail rather than silently coexist.
--   * REWRITE OF SIGNED HISTORY — the checkpoints themselves are append-only
--     and each links its predecessor's head, so removing a middle checkpoint
--     breaks the link.
--
-- What it does NOT do, stated so nobody assumes otherwise: this proves the
-- chain head advanced consistently. It does not prove any particular entry is
-- IN the chain — that needs an inclusion proof, which a flat hash chain cannot
-- give cheaply. A Merkle tree would; that is a larger change and is not
-- pretended here.

CREATE TABLE IF NOT EXISTS company_ledger_checkpoints (
    id             UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id     UUID NOT NULL REFERENCES companies(id) ON DELETE CASCADE,

    -- Which chain this commits to. One dialogue store per (company, stream).
    stream_key     TEXT NOT NULL,

    -- Head of the previous-frame hash chain at checkpoint time, and how many
    -- events it covers.
    chain_head     TEXT NOT NULL,
    event_count    BIGINT NOT NULL,

    -- The predecessor's chain_head, so the checkpoint sequence is itself a
    -- chain. NULL only for the first checkpoint of a stream.
    prev_chain_head TEXT,
    prev_checkpoint_id UUID REFERENCES company_ledger_checkpoints(id),

    signing_key_id   TEXT NOT NULL,
    signature_base64 TEXT NOT NULL,

    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_by     TEXT NOT NULL,

    CONSTRAINT company_ledger_checkpoints_event_count_check
        CHECK (event_count >= 0),
    CONSTRAINT company_ledger_checkpoints_chain_head_check
        CHECK (length(chain_head) > 0),
    -- First checkpoint has neither link; every later one has both.
    CONSTRAINT company_ledger_checkpoints_link_coherent_check
        CHECK (
            (prev_chain_head IS NULL AND prev_checkpoint_id IS NULL)
            OR (prev_chain_head IS NOT NULL AND prev_checkpoint_id IS NOT NULL)
        )
);

-- Equivocation guard: one checkpoint per (stream, event_count). A second one
-- at the same count with a different head is exactly the fork this detects, and
-- it must fail loudly rather than sit alongside the first.
CREATE UNIQUE INDEX IF NOT EXISTS company_ledger_checkpoints_stream_count_uniq
    ON company_ledger_checkpoints (company_id, stream_key, event_count);
CREATE INDEX IF NOT EXISTS company_ledger_checkpoints_stream_latest_idx
    ON company_ledger_checkpoints (company_id, stream_key, event_count DESC);

-- ── Monotonicity and append-only, enforced in the database ──────────────────
--
-- The truncation check lives here rather than in the handler because a
-- checkpoint lane that only holds when callers behave detects nothing: the
-- attacker this guards against is one who can write the table.

CREATE OR REPLACE FUNCTION public.company_ledger_checkpoints_forward_only()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    prior RECORD;
BEGIN
    SELECT id, chain_head, event_count
      INTO prior
      FROM public.company_ledger_checkpoints
     WHERE company_id = NEW.company_id
       AND stream_key = NEW.stream_key
     ORDER BY event_count DESC
     LIMIT 1;

    IF NOT FOUND THEN
        IF NEW.prev_chain_head IS NOT NULL THEN
            RAISE EXCEPTION
                'first checkpoint for a stream must not claim a predecessor'
                USING ERRCODE = 'check_violation';
        END IF;
        RETURN NEW;
    END IF;

    -- A checkpoint reporting fewer events than its predecessor is the
    -- truncation signature.
    IF NEW.event_count < prior.event_count THEN
        RAISE EXCEPTION
            'ledger checkpoint would move backwards: % events after a checkpoint at %',
            NEW.event_count, prior.event_count
            USING ERRCODE = 'check_violation';
    END IF;

    -- Later checkpoints must link the actual predecessor, so a middle
    -- checkpoint cannot be dropped without breaking the chain.
    IF NEW.prev_chain_head IS DISTINCT FROM prior.chain_head
    OR NEW.prev_checkpoint_id IS DISTINCT FROM prior.id THEN
        RAISE EXCEPTION
            'ledger checkpoint must link the current head of its stream'
            USING ERRCODE = 'check_violation';
    END IF;

    RETURN NEW;
END
$$;

COMMENT ON FUNCTION public.company_ledger_checkpoints_forward_only() IS
    'Refuses checkpoints that move the event count backwards (truncation) or fail to link their predecessor (dropped checkpoint).';

DROP TRIGGER IF EXISTS company_ledger_checkpoints_forward_only_trg
    ON public.company_ledger_checkpoints;
CREATE TRIGGER company_ledger_checkpoints_forward_only_trg
    BEFORE INSERT ON public.company_ledger_checkpoints
    FOR EACH ROW EXECUTE FUNCTION public.company_ledger_checkpoints_forward_only();

-- Checkpoints are evidence. Same append-only shape as the ledgers hardened in
-- 20260805120000.
DROP TRIGGER IF EXISTS company_ledger_checkpoints_append_only_trg
    ON public.company_ledger_checkpoints;
CREATE TRIGGER company_ledger_checkpoints_append_only_trg
    BEFORE UPDATE OR DELETE ON public.company_ledger_checkpoints
    FOR EACH ROW EXECUTE FUNCTION public.event_ledger_forbid_mutation();

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT, INSERT ON public.company_ledger_checkpoints TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_ledger_checkpoints TO hsm_company_readonly;
    END IF;
END
$$;
