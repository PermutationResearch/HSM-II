-- The encrypted checkpoint rows are already the immutable tool-cycle journal.
-- `company_tool_cycle_journal_heads` is only its allocation cursor.  Keep the
-- cursor as a disposable projection and verify it from the opaque journal at
-- transaction commit; do not duplicate private ciphertext in a public event
-- stream.

ALTER TABLE public.company_tool_cycle_journal_heads
    ADD CONSTRAINT company_tool_cycle_journal_heads_next_sequence_chk
    CHECK (next_sequence >= 0);

CREATE TABLE public.company_tool_cycle_journal_head_repair_receipts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    run_id UUID NOT NULL,
    cycle_session_id TEXT NOT NULL,
    cycle_turn BIGINT NOT NULL,
    checkpoint_count BIGINT NOT NULL CHECK (checkpoint_count >= 0),
    repaired_next_sequence BIGINT NOT NULL CHECK (repaired_next_sequence >= 0),
    request_id UUID NOT NULL,
    result JSONB NOT NULL CHECK (jsonb_typeof(result) = 'object'),
    created_by TEXT NOT NULL CHECK (char_length(btrim(created_by)) BETWEEN 1 AND 256),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_tool_cycle_head_repairs_key_fk
        FOREIGN KEY (company_id, run_id, cycle_session_id, cycle_turn)
        REFERENCES public.company_tool_cycle_journal_heads(
            company_id, run_id, cycle_session_id, cycle_turn
        ) ON DELETE CASCADE,
    CONSTRAINT company_tool_cycle_head_repairs_session_chk
        CHECK (char_length(btrim(cycle_session_id)) BETWEEN 1 AND 256),
    CONSTRAINT company_tool_cycle_head_repairs_turn_chk CHECK (cycle_turn >= 0),
    CONSTRAINT company_tool_cycle_head_repairs_request_uq
        UNIQUE (company_id, run_id, cycle_session_id, cycle_turn, request_id)
);

CREATE OR REPLACE FUNCTION public.company_tool_cycle_journal_head_repair_no_mutation()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE'
       AND NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'tool-cycle journal head repair receipts are append-only'
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER company_tool_cycle_journal_head_repairs_append_only
    BEFORE UPDATE OR DELETE ON public.company_tool_cycle_journal_head_repair_receipts
    FOR EACH ROW EXECUTE FUNCTION public.company_tool_cycle_journal_head_repair_no_mutation();

CREATE OR REPLACE FUNCTION public.company_tool_cycle_journal_heads_identity_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.run_id IS DISTINCT FROM OLD.run_id
       OR NEW.cycle_session_id IS DISTINCT FROM OLD.cycle_session_id
       OR NEW.cycle_turn IS DISTINCT FROM OLD.cycle_turn THEN
        RAISE EXCEPTION 'tool-cycle journal head identity is immutable'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_tool_cycle_journal_heads_forbid_delete()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    -- Company deletion is the physical tenant-retention boundary.  A normal
    -- caller cannot delete a head and thereby cascade away its checkpoints.
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'tool-cycle journal heads are append-only projections'
        USING ERRCODE = 'check_violation';
END
$$;

DROP TRIGGER IF EXISTS company_tool_cycle_journal_heads_identity_guard
    ON public.company_tool_cycle_journal_heads;
CREATE TRIGGER company_tool_cycle_journal_heads_identity_guard
    BEFORE UPDATE ON public.company_tool_cycle_journal_heads
    FOR EACH ROW EXECUTE FUNCTION public.company_tool_cycle_journal_heads_identity_guard();

DROP TRIGGER IF EXISTS company_tool_cycle_journal_heads_no_delete
    ON public.company_tool_cycle_journal_heads;
CREATE TRIGGER company_tool_cycle_journal_heads_no_delete
    BEFORE DELETE ON public.company_tool_cycle_journal_heads
    FOR EACH ROW EXECUTE FUNCTION public.company_tool_cycle_journal_heads_forbid_delete();

-- Preserve the existing private-data boundary while allowing a company
-- cascade to erase its local journal.  UPDATE and ordinary DELETE remain
-- forbidden; no encrypted content is returned by the replay API below.
CREATE OR REPLACE FUNCTION public.company_tool_cycle_checkpoints_append_only()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE'
       AND NOT EXISTS (SELECT 1 FROM public.companies WHERE id = OLD.company_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'tool-cycle checkpoints are append-only'
        USING ERRCODE = 'check_violation';
END
$$;

CREATE OR REPLACE FUNCTION public.company_replay_tool_cycle_journal_head(
    p_company_id UUID,
    p_run_id UUID,
    p_cycle_session_id TEXT,
    p_cycle_turn BIGINT
) RETURNS TABLE(
    checkpoint_count BIGINT,
    last_sequence BIGINT,
    next_sequence BIGINT,
    has_drift BOOLEAN,
    drift_kind TEXT
)
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_count BIGINT;
    v_min BIGINT;
    v_max BIGINT;
    v_expected BIGINT;
    v_projected BIGINT;
    v_head_exists BOOLEAN;
    v_valid BOOLEAN;
BEGIN
    SELECT COUNT(*)::BIGINT, MIN(checkpoint.sequence), MAX(checkpoint.sequence)
      INTO v_count, v_min, v_max
      FROM public.company_tool_cycle_checkpoints AS checkpoint
     WHERE checkpoint.company_id = p_company_id
       AND checkpoint.run_id = p_run_id
       AND checkpoint.cycle_session_id = p_cycle_session_id
       AND checkpoint.cycle_turn = p_cycle_turn;

    v_valid := v_count = 0 OR (v_min = 0 AND v_max = v_count - 1);
    v_expected := CASE WHEN v_count = 0 THEN 0 ELSE v_max END;

    SELECT EXISTS (
        SELECT 1
          FROM public.company_tool_cycle_journal_heads AS head
         WHERE head.company_id = p_company_id
           AND head.run_id = p_run_id
           AND head.cycle_session_id = p_cycle_session_id
           AND head.cycle_turn = p_cycle_turn
    ) INTO v_head_exists;
    IF v_head_exists THEN
        SELECT head.next_sequence
          INTO v_projected
          FROM public.company_tool_cycle_journal_heads AS head
         WHERE head.company_id = p_company_id
           AND head.run_id = p_run_id
           AND head.cycle_session_id = p_cycle_session_id
           AND head.cycle_turn = p_cycle_turn;
    ELSE
        v_projected := NULL;
    END IF;

    checkpoint_count := v_count;
    last_sequence := v_max;
    next_sequence := v_expected;
    has_drift := NOT v_valid OR NOT v_head_exists OR v_projected IS DISTINCT FROM v_expected;
    drift_kind := CASE
        WHEN NOT v_valid THEN 'history_corrupt'
        WHEN NOT v_head_exists THEN 'projection_missing'
        WHEN v_projected IS DISTINCT FROM v_expected THEN 'snapshot_mismatch'
        ELSE 'in_sync'
    END;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_assert_tool_cycle_journal_head(
    p_company_id UUID,
    p_run_id UUID,
    p_cycle_session_id TEXT,
    p_cycle_turn BIGINT
) RETURNS VOID
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE replayed RECORD;
BEGIN
    -- During a company cascade both rows disappear.  That is retention, not
    -- a replayable business transition, so there is nothing to validate.
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id = p_company_id) THEN
        RETURN;
    END IF;
    SELECT * INTO replayed
      FROM public.company_replay_tool_cycle_journal_head(
          p_company_id, p_run_id, p_cycle_session_id, p_cycle_turn
      );
    IF replayed.drift_kind <> 'in_sync' THEN
        RAISE EXCEPTION
            'tool-cycle journal head does not match immutable checkpoints: %',
            replayed.drift_kind
            USING ERRCODE = 'check_violation';
    END IF;
END
$$;

CREATE OR REPLACE FUNCTION public.company_tool_cycle_journal_head_replay_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE company_id UUID; run_id UUID; session_id TEXT; turn BIGINT;
BEGIN
    IF TG_OP = 'DELETE' THEN
        company_id := OLD.company_id;
        run_id := OLD.run_id;
        session_id := OLD.cycle_session_id;
        turn := OLD.cycle_turn;
    ELSE
        company_id := NEW.company_id;
        run_id := NEW.run_id;
        session_id := NEW.cycle_session_id;
        turn := NEW.cycle_turn;
    END IF;
    PERFORM public.company_assert_tool_cycle_journal_head(
        company_id, run_id, session_id, turn
    );
    RETURN NULL;
END
$$;

DROP TRIGGER IF EXISTS company_tool_cycle_journal_heads_replay_guard
    ON public.company_tool_cycle_journal_heads;
CREATE CONSTRAINT TRIGGER company_tool_cycle_journal_heads_replay_guard
    AFTER INSERT OR UPDATE OR DELETE ON public.company_tool_cycle_journal_heads
    DEFERRABLE INITIALLY DEFERRED
    FOR EACH ROW EXECUTE FUNCTION public.company_tool_cycle_journal_head_replay_guard();

DROP TRIGGER IF EXISTS company_tool_cycle_checkpoints_replay_guard
    ON public.company_tool_cycle_checkpoints;
CREATE CONSTRAINT TRIGGER company_tool_cycle_checkpoints_replay_guard
    AFTER INSERT OR UPDATE OR DELETE ON public.company_tool_cycle_checkpoints
    DEFERRABLE INITIALLY DEFERRED
    FOR EACH ROW EXECUTE FUNCTION public.company_tool_cycle_journal_head_replay_guard();

CREATE OR REPLACE FUNCTION public.company_tool_cycle_journal_head_projection_drift(
    p_company_id UUID,
    p_run_id UUID,
    p_cycle_session_id TEXT,
    p_cycle_turn BIGINT
) RETURNS TABLE(
    checkpoint_count BIGINT,
    last_sequence BIGINT,
    projected_next_sequence BIGINT,
    replayed_next_sequence BIGINT,
    has_drift BOOLEAN,
    drift_kind TEXT
)
LANGUAGE sql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT replay.checkpoint_count,
           replay.last_sequence,
           head.next_sequence,
           replay.next_sequence,
           replay.has_drift,
           replay.drift_kind
      FROM public.company_replay_tool_cycle_journal_head(
          $1, $2, $3, $4
      ) AS replay
      LEFT JOIN public.company_tool_cycle_journal_heads AS head
        ON head.company_id = $1
       AND head.run_id = $2
       AND head.cycle_session_id = $3
       AND head.cycle_turn = $4
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_tool_cycle_journal_head(
    p_company_id UUID,
    p_run_id UUID,
    p_cycle_session_id TEXT,
    p_cycle_turn BIGINT,
    p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    existing RECORD;
    replayed RECORD;
    result JSONB;
    inserted_count BIGINT;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin')
       OR NOT pg_has_role(session_user, 'hsm_admin', 'MEMBER') THEN
        RAISE EXCEPTION 'tool-cycle journal head repair requires hsm_admin'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'tool-cycle journal head repair request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;

    SELECT * INTO existing
      FROM public.company_tool_cycle_journal_head_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.run_id = p_run_id
       AND receipt.cycle_session_id = p_cycle_session_id
       AND receipt.cycle_turn = p_cycle_turn
       AND receipt.request_id = p_request_id;
    IF FOUND THEN
        RETURN jsonb_build_object(
            'receipt_id', existing.id,
            'result', existing.result,
            'idempotent', TRUE
        );
    END IF;

    SELECT * INTO replayed
      FROM public.company_replay_tool_cycle_journal_head(
          p_company_id, p_run_id, p_cycle_session_id, p_cycle_turn
      );
    IF replayed.drift_kind = 'history_corrupt' THEN
        RAISE EXCEPTION 'tool-cycle checkpoint history is structurally corrupt'
            USING ERRCODE = 'check_violation';
    END IF;
    IF replayed.drift_kind = 'projection_missing' THEN
        RAISE EXCEPTION 'tool-cycle journal head projection is missing'
            USING ERRCODE = 'check_violation';
    END IF;

    PERFORM set_config('hsm.projection_rebuild_kind', 'tool_cycle_journal_head', TRUE);
    UPDATE public.company_tool_cycle_journal_heads
       SET next_sequence = replayed.next_sequence
     WHERE company_id = p_company_id
       AND run_id = p_run_id
       AND cycle_session_id = p_cycle_session_id
       AND cycle_turn = p_cycle_turn;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'tool-cycle journal head projection is missing'
            USING ERRCODE = 'check_violation';
    END IF;

    result := jsonb_build_object(
        'repaired', TRUE,
        'checkpoint_count', replayed.checkpoint_count,
        'next_sequence', replayed.next_sequence,
        'drift_kind', replayed.drift_kind
    );
    INSERT INTO public.company_tool_cycle_journal_head_repair_receipts(
        company_id, run_id, cycle_session_id, cycle_turn,
        checkpoint_count, repaired_next_sequence, request_id, result, created_by
    ) VALUES (
        p_company_id, p_run_id, p_cycle_session_id, p_cycle_turn,
        replayed.checkpoint_count, replayed.next_sequence, p_request_id,
        result, session_user
    ) ON CONFLICT DO NOTHING;
    GET DIAGNOSTICS inserted_count = ROW_COUNT;

    SELECT * INTO existing
      FROM public.company_tool_cycle_journal_head_repair_receipts AS receipt
     WHERE receipt.company_id = p_company_id
       AND receipt.run_id = p_run_id
       AND receipt.cycle_session_id = p_cycle_session_id
       AND receipt.cycle_turn = p_cycle_turn
       AND receipt.request_id = p_request_id;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'tool-cycle journal head repair receipt was lost to a conflicting append'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN jsonb_build_object(
        'receipt_id', existing.id,
        'result', existing.result,
        'idempotent', inserted_count = 0
    );
END
$$;

REVOKE ALL ON FUNCTION public.company_replay_tool_cycle_journal_head(UUID, UUID, TEXT, BIGINT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_tool_cycle_journal_head_projection_drift(UUID, UUID, TEXT, BIGINT) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_rebuild_tool_cycle_journal_head(UUID, UUID, TEXT, BIGINT, UUID) FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE ON public.company_tool_cycle_journal_head_repair_receipts FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT SELECT ON public.company_tool_cycle_journal_head_repair_receipts TO hsm_admin;
        GRANT EXECUTE ON FUNCTION
            public.company_rebuild_tool_cycle_journal_head(UUID, UUID, TEXT, BIGINT, UUID)
            TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_replay_tool_cycle_journal_head(UUID, UUID, TEXT, BIGINT),
            public.company_tool_cycle_journal_head_projection_drift(UUID, UUID, TEXT, BIGINT)
            TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT EXECUTE ON FUNCTION
            public.company_replay_tool_cycle_journal_head(UUID, UUID, TEXT, BIGINT),
            public.company_tool_cycle_journal_head_projection_drift(UUID, UUID, TEXT, BIGINT)
            TO hsm_company_readonly;
    END IF;
END
$$;

COMMENT ON TABLE public.company_tool_cycle_journal_head_repair_receipts IS
    'Append-only evidence for admin repair of the private journal allocation cursor; encrypted checkpoint payloads remain private.';
COMMENT ON FUNCTION public.company_replay_tool_cycle_journal_head(UUID, UUID, TEXT, BIGINT) IS
    'Replays only the structural sequence head from immutable private checkpoint rows; it never returns encrypted content.';
