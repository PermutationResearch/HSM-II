-- Move the four projection-repair receipt tables into the governed ledger
-- (family 'projection_repair'), following 20261004040000.
--
--   company_projection_repair_receipts                -> action projection_repair_receipt
--   company_workflow_frame_projection_repair_receipts -> action workflow_frame_projection_repair_receipt
--   company_run_fork_projection_repair_receipts       -> action run_fork_projection_repair_receipt
--   company_tool_cycle_journal_head_repair_receipts   -> action tool_cycle_journal_head_repair_receipt
--
-- The writers are about thirty hsm_admin-gated SECURITY DEFINER repair
-- functions (company_rebuild_*), all with the same shape: a plain INSERT into
-- the receipt relation, then a read-back by (company, aggregate, request_id).
-- None use RETURNING or %ROWTYPE; only company_rebuild_tool_cycle_journal_head
-- uses ON CONFLICT DO NOTHING (measured with pg_proc on the replayed chain).
-- Each old name becomes a projection view over governance_events_stored. The
-- INSTEAD OF INSERT trigger on that view is the only path that writes these
-- receipts, and it writes them into the ledger. That keeps every repair function byte-for-byte unchanged,
-- including the `_legacy_v17` copies that later proofs compare by md5.
--
-- Properties carried over from the tables:
--   * UNIQUE constraints become unique partial indexes on the ledger. They use
--     the same expressions as the projection columns, so the read-back lookups
--     in the repair functions stay index-backed.
--   * CHECK constraints, column types and the tool-cycle head FK become the
--     guard below. The guard also accepts only the expected payload key set,
--     so a projection row always round-trips to the original column types.
--   * Only the owner (the SECURITY DEFINER repair functions) could INSERT into
--     the old tables. hsm_company_runtime can INSERT into governance_events, so
--     the guard requires the ledger owner as current_user. Without that check
--     the runtime could forge a repair receipt.
--   * The tool-cycle writer's ON CONFLICT DO NOTHING keeps its meaning: its
--     ledger insert names the matching partial unique index as the conflict
--     target and reports zero rows on a conflict, so a concurrent duplicate
--     repair still returns idempotent instead of failing with 23505.
--   * Read grants are copied table by table. The views run with owner rights,
--     as in 20261004040000, so readers need no grant on the ledger itself.
--     Only company_run_fork_projection_repair_receipts had row-level security
--     (company_isolation, enabled, not forced). Its view keeps it as a
--     security_barrier predicate with the same bypass rules: superuser,
--     BYPASSRLS, or the owner (the SECURITY DEFINER repair functions).
--   * Append-only and company-cascade behaviour now come from the ledger's own
--     guards. The receipts also join the company journal hash chain, which the
--     old tables were never part of.
--   * The projection views read governance_events_stored directly, not the
--     retention-filtered governance_events view. Repair receipts never age out
--     of the read path, which matches the old tables.
--
-- The aggregate-kind domain used to be the company_projection_repair_receipts_kind_chk
-- CHECK, kept in lockstep with company_event_schema_registry_kind_chk by the
-- event-sourcing migrations. The guard now derives it from that registry
-- constraint itself, so a future migration that widens the registry domain
-- widens this one too. Such a migration should drop
-- ('company_projection_repair_receipts', ...) from its constraint loop: that
-- relation is a view now and carries no constraint to rewrite.

-- ── 1. Guard ────────────────────────────────────────────────────────────────

CREATE OR REPLACE FUNCTION public.company_projection_repair_kind_allowed(p_kind TEXT)
RETURNS BOOLEAN
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    definition TEXT;
BEGIN
    SELECT pg_get_constraintdef(con.oid)
      INTO definition
      FROM pg_constraint AS con
     WHERE con.conrelid = 'public.company_event_schema_registry'::regclass
       AND con.conname = 'company_event_schema_registry_kind_chk';
    IF definition IS NULL THEN
        RAISE EXCEPTION 'company_event_schema_registry_kind_chk is missing';
    END IF;
    RETURN p_kind IS NOT NULL AND p_kind ~ '^[a-z_]+$'
       AND position(quote_literal(p_kind) IN definition) > 0;
END
$$;
REVOKE ALL ON FUNCTION public.company_projection_repair_kind_allowed(TEXT) FROM PUBLIC;

CREATE OR REPLACE FUNCTION public.company_projection_repair_governance_guard()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
DECLARE
    p JSONB := NEW.payload;
    keys TEXT[];
BEGIN
    IF NEW.family IS DISTINCT FROM 'projection_repair'
       AND NEW.action NOT IN ('projection_repair_receipt',
                              'workflow_frame_projection_repair_receipt',
                              'run_fork_projection_repair_receipt',
                              'tool_cycle_journal_head_repair_receipt') THEN
        RETURN NEW;
    END IF;
    IF current_user IS DISTINCT FROM (
        SELECT pg_get_userbyid(c.relowner) FROM pg_class AS c
         WHERE c.oid = 'public.governance_events_stored'::regclass) THEN
        RAISE EXCEPTION 'projection repair receipts are written only by the repair functions'
            USING ERRCODE = 'insufficient_privilege';
    END IF;
    IF NEW.family IS DISTINCT FROM 'projection_repair' OR NEW.origin <> 'system'
       OR jsonb_typeof(p) IS DISTINCT FROM 'object'
       OR jsonb_typeof(p->'result') IS DISTINCT FROM 'object'
       OR jsonb_typeof(p->'aggregate_version') IS DISTINCT FROM 'number'
          AND NEW.action <> 'tool_cycle_journal_head_repair_receipt'
       OR jsonb_typeof(p->'request_id') IS DISTINCT FROM 'string'
       OR jsonb_typeof(p->'created_by') IS DISTINCT FROM 'string'
       OR NEW.actor IS DISTINCT FROM p->>'created_by' THEN
        RAISE EXCEPTION 'projection repair governance receipt envelope is invalid'
            USING ERRCODE = 'check_violation';
    END IF;
    SELECT array_agg(k ORDER BY k) INTO keys FROM jsonb_object_keys(p) AS k;

    -- The UUID and BIGINT casts below deliberately refuse malformed payloads.
    IF NEW.action = 'projection_repair_receipt' THEN
        IF keys IS DISTINCT FROM ARRAY['aggregate_id','aggregate_kind','aggregate_version',
               'created_by','deleted','request_id','result','schema','source_event_id']
           OR p->>'schema' IS DISTINCT FROM 'company-os.projection-repair-receipt/v1'
           OR NOT public.company_projection_repair_kind_allowed(p->>'aggregate_kind')
           OR NEW.subject_type IS DISTINCT FROM p->>'aggregate_kind'
           OR NEW.subject_id::UUID IS DISTINCT FROM (p->>'aggregate_id')::UUID
           OR NEW.subject_id IS DISTINCT FROM p->>'aggregate_id'
           OR (p->>'aggregate_version')::BIGINT <= 0
           OR (p->>'source_event_id')::UUID IS NULL
           OR (p->>'request_id')::UUID IS NULL
           OR jsonb_typeof(p->'deleted') IS DISTINCT FROM 'boolean'
           OR btrim(p->>'created_by') = '' OR char_length(p->>'created_by') > 200 THEN
            RAISE EXCEPTION 'projection repair receipt payload is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
    ELSIF NEW.action = 'workflow_frame_projection_repair_receipt' THEN
        IF keys IS DISTINCT FROM ARRAY['aggregate_version','created_by','frame_id',
               'request_id','result','schema','source_event_id']
           OR p->>'schema' IS DISTINCT FROM 'company-os.workflow-frame-projection-repair-receipt/v1'
           OR NEW.subject_type IS DISTINCT FROM 'workflow_frame'
           OR NEW.subject_id::UUID IS DISTINCT FROM (p->>'frame_id')::UUID
           OR NEW.subject_id IS DISTINCT FROM p->>'frame_id'
           OR (p->>'aggregate_version')::BIGINT <= 0
           OR (p->>'source_event_id')::UUID IS NULL
           OR (p->>'request_id')::UUID IS NULL
           OR char_length(btrim(p->>'created_by')) NOT BETWEEN 1 AND 200 THEN
            RAISE EXCEPTION 'workflow frame projection repair receipt payload is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
    ELSIF NEW.action = 'run_fork_projection_repair_receipt' THEN
        IF keys IS DISTINCT FROM ARRAY['aggregate_id','aggregate_kind','aggregate_version',
               'created_by','request_id','result','schema','source_event_id']
           OR p->>'schema' IS DISTINCT FROM 'company-os.run-fork-projection-repair-receipt/v1'
           OR p->>'aggregate_kind' NOT IN ('run_fork','run_fork_branch',
                                           'run_fork_branch_execution_intent','active_model')
           OR NEW.subject_type IS DISTINCT FROM p->>'aggregate_kind'
           OR NEW.subject_id::UUID IS DISTINCT FROM (p->>'aggregate_id')::UUID
           OR NEW.subject_id IS DISTINCT FROM p->>'aggregate_id'
           OR (p->>'aggregate_version')::BIGINT <= 0
           OR (p->>'source_event_id')::UUID IS NULL
           OR (p->>'request_id')::UUID IS NULL
           OR char_length(btrim(p->>'created_by')) NOT BETWEEN 1 AND 256 THEN
            RAISE EXCEPTION 'run-fork projection repair receipt payload is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
    ELSIF NEW.action = 'tool_cycle_journal_head_repair_receipt' THEN
        IF keys IS DISTINCT FROM ARRAY['checkpoint_count','created_by','cycle_session_id',
               'cycle_turn','repaired_next_sequence','request_id','result','run_id','schema']
           OR p->>'schema' IS DISTINCT FROM 'company-os.tool-cycle-journal-head-repair-receipt/v1'
           OR NEW.subject_type IS DISTINCT FROM 'tool_cycle_journal_head'
           OR NEW.subject_id::UUID IS DISTINCT FROM (p->>'run_id')::UUID
           OR NEW.subject_id IS DISTINCT FROM p->>'run_id'
           OR jsonb_typeof(p->'cycle_session_id') IS DISTINCT FROM 'string'
           OR char_length(btrim(p->>'cycle_session_id')) NOT BETWEEN 1 AND 256
           OR (p->>'cycle_turn')::BIGINT < 0
           OR (p->>'checkpoint_count')::BIGINT < 0
           OR (p->>'repaired_next_sequence')::BIGINT < 0
           OR (p->>'request_id')::UUID IS NULL
           OR char_length(btrim(p->>'created_by')) NOT BETWEEN 1 AND 256 THEN
            RAISE EXCEPTION 'tool-cycle journal head repair receipt payload is invalid'
                USING ERRCODE = 'check_violation';
        END IF;
        -- Replaces company_tool_cycle_head_repairs_key_fk at insert time.
        IF NOT EXISTS (
            SELECT 1 FROM public.company_tool_cycle_journal_heads AS head
             WHERE head.company_id = NEW.company_id
               AND head.run_id = (p->>'run_id')::UUID
               AND head.cycle_session_id = p->>'cycle_session_id'
               AND head.cycle_turn = (p->>'cycle_turn')::BIGINT
        ) THEN
            RAISE EXCEPTION 'tool-cycle journal head repair receipt requires its journal head'
                USING ERRCODE = 'foreign_key_violation';
        END IF;
    ELSE
        RAISE EXCEPTION 'unknown projection repair receipt action %', NEW.action
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;
REVOKE ALL ON FUNCTION public.company_projection_repair_governance_guard() FROM PUBLIC;

CREATE TRIGGER projection_repair_governance_guard
    BEFORE INSERT ON public.governance_events_stored
    FOR EACH ROW EXECUTE FUNCTION public.company_projection_repair_governance_guard();

-- ── 2. Uniqueness carried over from the tables ──────────────────────────────

CREATE UNIQUE INDEX uq_projection_repair_governance_request
    ON public.governance_events_stored
       (company_id, subject_type, (subject_id::UUID), ((payload->>'request_id')::UUID))
    WHERE action = 'projection_repair_receipt' AND family = 'projection_repair';
CREATE UNIQUE INDEX uq_workflow_frame_repair_governance_request
    ON public.governance_events_stored
       (company_id, (subject_id::UUID), ((payload->>'request_id')::UUID))
    WHERE action = 'workflow_frame_projection_repair_receipt' AND family = 'projection_repair';
CREATE UNIQUE INDEX uq_run_fork_repair_governance_request
    ON public.governance_events_stored
       (company_id, subject_type, (subject_id::UUID), ((payload->>'request_id')::UUID))
    WHERE action = 'run_fork_projection_repair_receipt' AND family = 'projection_repair';
CREATE UNIQUE INDEX uq_tool_cycle_head_repair_governance_request
    ON public.governance_events_stored
       (company_id, (subject_id::UUID), (payload->>'cycle_session_id'),
        ((payload->>'cycle_turn')::BIGINT), ((payload->>'request_id')::UUID))
    WHERE action = 'tool_cycle_journal_head_repair_receipt' AND family = 'projection_repair';

-- ── 3. Lossless backfill ────────────────────────────────────────────────────

INSERT INTO public.governance_events_stored
    (id, company_id, actor, action, subject_type, subject_id, payload, origin, family, created_at)
SELECT r.id, r.company_id, r.created_by, 'projection_repair_receipt',
       r.aggregate_kind, r.aggregate_id::TEXT,
       (to_jsonb(r) - 'id' - 'company_id' - 'created_at') ||
           jsonb_build_object('schema', 'company-os.projection-repair-receipt/v1'),
       'system', 'projection_repair', r.created_at
  FROM public.company_projection_repair_receipts AS r;

INSERT INTO public.governance_events_stored
    (id, company_id, actor, action, subject_type, subject_id, payload, origin, family, created_at)
SELECT r.id, r.company_id, r.created_by, 'workflow_frame_projection_repair_receipt',
       'workflow_frame', r.frame_id::TEXT,
       (to_jsonb(r) - 'id' - 'company_id' - 'created_at') ||
           jsonb_build_object('schema', 'company-os.workflow-frame-projection-repair-receipt/v1'),
       'system', 'projection_repair', r.created_at
  FROM public.company_workflow_frame_projection_repair_receipts AS r;

INSERT INTO public.governance_events_stored
    (id, company_id, actor, action, subject_type, subject_id, payload, origin, family, created_at)
SELECT r.id, r.company_id, r.created_by, 'run_fork_projection_repair_receipt',
       r.aggregate_kind, r.aggregate_id::TEXT,
       (to_jsonb(r) - 'id' - 'company_id' - 'created_at') ||
           jsonb_build_object('schema', 'company-os.run-fork-projection-repair-receipt/v1'),
       'system', 'projection_repair', r.created_at
  FROM public.company_run_fork_projection_repair_receipts AS r;

INSERT INTO public.governance_events_stored
    (id, company_id, actor, action, subject_type, subject_id, payload, origin, family, created_at)
SELECT r.id, r.company_id, r.created_by, 'tool_cycle_journal_head_repair_receipt',
       'tool_cycle_journal_head', r.run_id::TEXT,
       (to_jsonb(r) - 'id' - 'company_id' - 'created_at') ||
           jsonb_build_object('schema', 'company-os.tool-cycle-journal-head-repair-receipt/v1'),
       'system', 'projection_repair', r.created_at
  FROM public.company_tool_cycle_journal_head_repair_receipts AS r;

-- Keep the exact pre-move rows so the projections can be compared to them
-- after the tables are gone.
CREATE TEMP TABLE projection_repair_before_main ON COMMIT DROP AS
    SELECT * FROM public.company_projection_repair_receipts;
CREATE TEMP TABLE projection_repair_before_frame ON COMMIT DROP AS
    SELECT * FROM public.company_workflow_frame_projection_repair_receipts;
CREATE TEMP TABLE projection_repair_before_run_fork ON COMMIT DROP AS
    SELECT * FROM public.company_run_fork_projection_repair_receipts;
CREATE TEMP TABLE projection_repair_before_tool_cycle ON COMMIT DROP AS
    SELECT * FROM public.company_tool_cycle_journal_head_repair_receipts;

DO $verify_projection_repair_backfill$
BEGIN
    IF EXISTS (
        SELECT 1 FROM public.company_projection_repair_receipts r
        LEFT JOIN public.governance_events_stored e ON e.id = r.id
        WHERE e.id IS NULL OR e.company_id IS DISTINCT FROM r.company_id
           OR e.created_at IS DISTINCT FROM r.created_at
           OR e.origin IS DISTINCT FROM 'system' OR e.family IS DISTINCT FROM 'projection_repair'
           OR e.action IS DISTINCT FROM 'projection_repair_receipt'
           OR e.actor IS DISTINCT FROM r.created_by
           OR e.subject_type IS DISTINCT FROM r.aggregate_kind
           OR e.subject_id IS DISTINCT FROM r.aggregate_id::TEXT
           OR e.payload IS DISTINCT FROM ((to_jsonb(r) - 'id' - 'company_id' - 'created_at') ||
                jsonb_build_object('schema', 'company-os.projection-repair-receipt/v1'))
    ) OR EXISTS (
        SELECT 1 FROM public.company_workflow_frame_projection_repair_receipts r
        LEFT JOIN public.governance_events_stored e ON e.id = r.id
        WHERE e.id IS NULL OR e.company_id IS DISTINCT FROM r.company_id
           OR e.created_at IS DISTINCT FROM r.created_at
           OR e.origin IS DISTINCT FROM 'system' OR e.family IS DISTINCT FROM 'projection_repair'
           OR e.action IS DISTINCT FROM 'workflow_frame_projection_repair_receipt'
           OR e.actor IS DISTINCT FROM r.created_by
           OR e.subject_type IS DISTINCT FROM 'workflow_frame'
           OR e.subject_id IS DISTINCT FROM r.frame_id::TEXT
           OR e.payload IS DISTINCT FROM ((to_jsonb(r) - 'id' - 'company_id' - 'created_at') ||
                jsonb_build_object('schema', 'company-os.workflow-frame-projection-repair-receipt/v1'))
    ) OR EXISTS (
        SELECT 1 FROM public.company_run_fork_projection_repair_receipts r
        LEFT JOIN public.governance_events_stored e ON e.id = r.id
        WHERE e.id IS NULL OR e.company_id IS DISTINCT FROM r.company_id
           OR e.created_at IS DISTINCT FROM r.created_at
           OR e.origin IS DISTINCT FROM 'system' OR e.family IS DISTINCT FROM 'projection_repair'
           OR e.action IS DISTINCT FROM 'run_fork_projection_repair_receipt'
           OR e.actor IS DISTINCT FROM r.created_by
           OR e.subject_type IS DISTINCT FROM r.aggregate_kind
           OR e.subject_id IS DISTINCT FROM r.aggregate_id::TEXT
           OR e.payload IS DISTINCT FROM ((to_jsonb(r) - 'id' - 'company_id' - 'created_at') ||
                jsonb_build_object('schema', 'company-os.run-fork-projection-repair-receipt/v1'))
    ) OR EXISTS (
        SELECT 1 FROM public.company_tool_cycle_journal_head_repair_receipts r
        LEFT JOIN public.governance_events_stored e ON e.id = r.id
        WHERE e.id IS NULL OR e.company_id IS DISTINCT FROM r.company_id
           OR e.created_at IS DISTINCT FROM r.created_at
           OR e.origin IS DISTINCT FROM 'system' OR e.family IS DISTINCT FROM 'projection_repair'
           OR e.action IS DISTINCT FROM 'tool_cycle_journal_head_repair_receipt'
           OR e.actor IS DISTINCT FROM r.created_by
           OR e.subject_type IS DISTINCT FROM 'tool_cycle_journal_head'
           OR e.subject_id IS DISTINCT FROM r.run_id::TEXT
           OR e.payload IS DISTINCT FROM ((to_jsonb(r) - 'id' - 'company_id' - 'created_at') ||
                jsonb_build_object('schema', 'company-os.tool-cycle-journal-head-repair-receipt/v1'))
    ) THEN
        RAISE EXCEPTION 'projection repair receipt backfill is not lossless';
    END IF;
END
$verify_projection_repair_backfill$;

-- ── 4. Old relations become projections ─────────────────────────────────────

DROP TABLE public.company_projection_repair_receipts;
DROP TABLE public.company_workflow_frame_projection_repair_receipts;
DROP TABLE public.company_run_fork_projection_repair_receipts;
DROP TABLE public.company_tool_cycle_journal_head_repair_receipts;

DROP FUNCTION IF EXISTS public.company_workflow_frame_projection_repair_no_mutation();
DROP FUNCTION IF EXISTS public.company_run_fork_projection_repair_no_mutation();

CREATE OR REPLACE FUNCTION public.company_projection_repair_rls_visible(p_company_id UUID)
RETURNS BOOLEAN
LANGUAGE plpgsql
STABLE
SET search_path = pg_catalog, public
AS $$
BEGIN
    -- The bypass rules of an enabled, unforced RLS policy: superuser,
    -- BYPASSRLS, or the owner. They are checked first because a bypassing
    -- role (hsm_admin) never evaluated the policy expression and holds no
    -- EXECUTE on app_current_company_id(). Everyone else sees only the
    -- signed tenant.
    IF EXISTS (SELECT 1 FROM pg_roles AS r
                WHERE r.rolname = current_user AND (r.rolsuper OR r.rolbypassrls))
       OR pg_has_role(current_user,
                      (SELECT c.relowner FROM pg_class AS c
                        WHERE c.oid = 'public.governance_events_stored'::regclass),
                      'USAGE') THEN
        RETURN TRUE;
    END IF;
    RETURN p_company_id = public.app_current_company_id();
END
$$;
REVOKE ALL ON FUNCTION public.company_projection_repair_rls_visible(UUID) FROM PUBLIC;

CREATE VIEW public.company_projection_repair_receipts AS
SELECT e.id, e.company_id,
       e.subject_type AS aggregate_kind,
       e.subject_id::UUID AS aggregate_id,
       (e.payload->>'aggregate_version')::BIGINT AS aggregate_version,
       (e.payload->>'source_event_id')::UUID AS source_event_id,
       (e.payload->>'request_id')::UUID AS request_id,
       (e.payload->>'deleted')::BOOLEAN AS deleted,
       e.payload->'result' AS result,
       e.payload->>'created_by' AS created_by,
       e.created_at
  FROM public.governance_events_stored AS e
 WHERE e.action = 'projection_repair_receipt' AND e.family = 'projection_repair';

CREATE VIEW public.company_workflow_frame_projection_repair_receipts AS
SELECT e.id, e.company_id,
       e.subject_id::UUID AS frame_id,
       (e.payload->>'aggregate_version')::BIGINT AS aggregate_version,
       (e.payload->>'source_event_id')::UUID AS source_event_id,
       (e.payload->>'request_id')::UUID AS request_id,
       e.payload->'result' AS result,
       e.payload->>'created_by' AS created_by,
       e.created_at
  FROM public.governance_events_stored AS e
 WHERE e.action = 'workflow_frame_projection_repair_receipt' AND e.family = 'projection_repair';

CREATE VIEW public.company_run_fork_projection_repair_receipts
WITH (security_barrier = true) AS
SELECT e.id, e.company_id,
       e.subject_type AS aggregate_kind,
       e.subject_id::UUID AS aggregate_id,
       (e.payload->>'aggregate_version')::BIGINT AS aggregate_version,
       (e.payload->>'source_event_id')::UUID AS source_event_id,
       (e.payload->>'request_id')::UUID AS request_id,
       e.payload->'result' AS result,
       e.payload->>'created_by' AS created_by,
       e.created_at
  FROM public.governance_events_stored AS e
 WHERE e.action = 'run_fork_projection_repair_receipt' AND e.family = 'projection_repair'
   AND public.company_projection_repair_rls_visible(e.company_id);

CREATE VIEW public.company_tool_cycle_journal_head_repair_receipts AS
SELECT e.id, e.company_id,
       e.subject_id::UUID AS run_id,
       e.payload->>'cycle_session_id' AS cycle_session_id,
       (e.payload->>'cycle_turn')::BIGINT AS cycle_turn,
       (e.payload->>'checkpoint_count')::BIGINT AS checkpoint_count,
       (e.payload->>'repaired_next_sequence')::BIGINT AS repaired_next_sequence,
       (e.payload->>'request_id')::UUID AS request_id,
       e.payload->'result' AS result,
       e.payload->>'created_by' AS created_by,
       e.created_at
  FROM public.governance_events_stored AS e
 WHERE e.action = 'tool_cycle_journal_head_repair_receipt' AND e.family = 'projection_repair';

-- The tables' column defaults, so a writer that omits id/created_at gets the
-- same values it got before.
ALTER VIEW public.company_projection_repair_receipts
    ALTER COLUMN id SET DEFAULT gen_random_uuid(),
    ALTER COLUMN created_at SET DEFAULT clock_timestamp();
ALTER VIEW public.company_workflow_frame_projection_repair_receipts
    ALTER COLUMN id SET DEFAULT gen_random_uuid(),
    ALTER COLUMN created_at SET DEFAULT clock_timestamp();
ALTER VIEW public.company_run_fork_projection_repair_receipts
    ALTER COLUMN id SET DEFAULT gen_random_uuid(),
    ALTER COLUMN created_at SET DEFAULT clock_timestamp();
ALTER VIEW public.company_tool_cycle_journal_head_repair_receipts
    ALTER COLUMN id SET DEFAULT gen_random_uuid(),
    ALTER COLUMN created_at SET DEFAULT clock_timestamp();

-- ── 5. The single write path: view INSERT -> governed ledger ────────────────

CREATE OR REPLACE FUNCTION public.company_projection_repair_receipt_append()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_action TEXT;
    v_schema TEXT;
    v_subject_type TEXT;
    v_subject_id TEXT;
    v_payload JSONB;
BEGIN
    v_payload := to_jsonb(NEW) - 'id' - 'company_id' - 'created_at';
    IF TG_TABLE_NAME = 'company_projection_repair_receipts' THEN
        v_action := 'projection_repair_receipt';
        v_schema := 'company-os.projection-repair-receipt/v1';
        v_subject_type := v_payload->>'aggregate_kind';
        v_subject_id := v_payload->>'aggregate_id';
    ELSIF TG_TABLE_NAME = 'company_workflow_frame_projection_repair_receipts' THEN
        v_action := 'workflow_frame_projection_repair_receipt';
        v_schema := 'company-os.workflow-frame-projection-repair-receipt/v1';
        v_subject_type := 'workflow_frame';
        v_subject_id := v_payload->>'frame_id';
    ELSIF TG_TABLE_NAME = 'company_run_fork_projection_repair_receipts' THEN
        v_action := 'run_fork_projection_repair_receipt';
        v_schema := 'company-os.run-fork-projection-repair-receipt/v1';
        v_subject_type := v_payload->>'aggregate_kind';
        v_subject_id := v_payload->>'aggregate_id';
    ELSIF TG_TABLE_NAME = 'company_tool_cycle_journal_head_repair_receipts' THEN
        v_action := 'tool_cycle_journal_head_repair_receipt';
        v_schema := 'company-os.tool-cycle-journal-head-repair-receipt/v1';
        v_subject_type := 'tool_cycle_journal_head';
        v_subject_id := v_payload->>'run_id';
    ELSE
        RAISE EXCEPTION 'unexpected projection repair receipt relation %', TG_TABLE_NAME;
    END IF;
    v_payload := v_payload || jsonb_build_object('schema', v_schema);
    IF v_action = 'tool_cycle_journal_head_repair_receipt' THEN
        -- company_rebuild_tool_cycle_journal_head inserts with ON CONFLICT DO
        -- NOTHING and reads ROW_COUNT; RETURN NULL reports the skipped row.
        INSERT INTO public.governance_events_stored
            (id, company_id, actor, action, subject_type, subject_id, payload,
             origin, family, created_at)
        VALUES (NEW.id, NEW.company_id, NEW.created_by, v_action, v_subject_type,
                v_subject_id, v_payload, 'system', 'projection_repair', NEW.created_at)
        ON CONFLICT (company_id, (subject_id::UUID), (payload->>'cycle_session_id'),
                     ((payload->>'cycle_turn')::BIGINT), ((payload->>'request_id')::UUID))
            WHERE action = 'tool_cycle_journal_head_repair_receipt'
              AND family = 'projection_repair'
        DO NOTHING;
        IF NOT FOUND THEN
            RETURN NULL;
        END IF;
        RETURN NEW;
    END IF;
    INSERT INTO public.governance_events_stored
        (id, company_id, actor, action, subject_type, subject_id, payload,
         origin, family, created_at)
    VALUES (NEW.id, NEW.company_id, NEW.created_by, v_action, v_subject_type, v_subject_id,
            v_payload, 'system', 'projection_repair', NEW.created_at);
    RETURN NEW;
END
$$;
REVOKE ALL ON FUNCTION public.company_projection_repair_receipt_append() FROM PUBLIC;

CREATE TRIGGER projection_repair_receipt_append
    INSTEAD OF INSERT ON public.company_projection_repair_receipts
    FOR EACH ROW EXECUTE FUNCTION public.company_projection_repair_receipt_append();
CREATE TRIGGER projection_repair_receipt_append
    INSTEAD OF INSERT ON public.company_workflow_frame_projection_repair_receipts
    FOR EACH ROW EXECUTE FUNCTION public.company_projection_repair_receipt_append();
CREATE TRIGGER projection_repair_receipt_append
    INSTEAD OF INSERT ON public.company_run_fork_projection_repair_receipts
    FOR EACH ROW EXECUTE FUNCTION public.company_projection_repair_receipt_append();
CREATE TRIGGER projection_repair_receipt_append
    INSTEAD OF INSERT ON public.company_tool_cycle_journal_head_repair_receipts
    FOR EACH ROW EXECUTE FUNCTION public.company_projection_repair_receipt_append();

-- ── 6. Grants: the read grants the tables carried, nothing writable ─────────

REVOKE ALL ON public.company_projection_repair_receipts,
              public.company_workflow_frame_projection_repair_receipts,
              public.company_run_fork_projection_repair_receipts,
              public.company_tool_cycle_journal_head_repair_receipts FROM PUBLIC;
DO $grant_projection_repair_reads$
DECLARE
    grant_row RECORD;
BEGIN
    -- Exactly the SELECT grants the tables carried (measured on the replayed chain).
    FOR grant_row IN
        SELECT * FROM (VALUES
            ('company_projection_repair_receipts', 'hsm_admin'),
            ('company_projection_repair_receipts', 'hsm_company_runtime'),
            ('company_projection_repair_receipts', 'hsm_company_readonly'),
            ('company_workflow_frame_projection_repair_receipts', 'hsm_admin'),
            ('company_workflow_frame_projection_repair_receipts', 'hsm_company_runtime'),
            ('company_workflow_frame_projection_repair_receipts', 'hsm_company_readonly'),
            ('company_run_fork_projection_repair_receipts', 'hsm_admin'),
            ('company_run_fork_projection_repair_receipts', 'hsm_company_runtime'),
            ('company_run_fork_projection_repair_receipts', 'hsm_company_readonly'),
            ('company_tool_cycle_journal_head_repair_receipts', 'hsm_admin')
        ) AS g(relation, role_name)
    LOOP
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = grant_row.role_name) THEN
            EXECUTE format('GRANT SELECT ON public.%I TO %I',
                           grant_row.relation, grant_row.role_name);
        END IF;
    END LOOP;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_admin') THEN
        GRANT EXECUTE ON FUNCTION public.company_projection_repair_rls_visible(UUID) TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT EXECUTE ON FUNCTION public.company_projection_repair_rls_visible(UUID) TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT EXECUTE ON FUNCTION public.company_projection_repair_rls_visible(UUID) TO hsm_company_readonly;
    END IF;
END
$grant_projection_repair_reads$;

-- ── 7. The projections reproduce the old tables exactly ─────────────────────

DO $verify_projection_repair_projection$
BEGIN
    IF EXISTS (SELECT * FROM projection_repair_before_main
               EXCEPT SELECT * FROM public.company_projection_repair_receipts)
       OR EXISTS (SELECT * FROM public.company_projection_repair_receipts
                  EXCEPT SELECT * FROM projection_repair_before_main)
       OR EXISTS (SELECT * FROM projection_repair_before_frame
                  EXCEPT SELECT * FROM public.company_workflow_frame_projection_repair_receipts)
       OR EXISTS (SELECT * FROM public.company_workflow_frame_projection_repair_receipts
                  EXCEPT SELECT * FROM projection_repair_before_frame)
       OR EXISTS (SELECT * FROM projection_repair_before_run_fork
                  EXCEPT SELECT * FROM public.company_run_fork_projection_repair_receipts)
       OR EXISTS (SELECT * FROM public.company_run_fork_projection_repair_receipts
                  EXCEPT SELECT * FROM projection_repair_before_run_fork)
       OR EXISTS (SELECT * FROM projection_repair_before_tool_cycle
                  EXCEPT SELECT * FROM public.company_tool_cycle_journal_head_repair_receipts)
       OR EXISTS (SELECT * FROM public.company_tool_cycle_journal_head_repair_receipts
                  EXCEPT SELECT * FROM projection_repair_before_tool_cycle) THEN
        RAISE EXCEPTION 'projection repair receipt projection does not reproduce the moved rows';
    END IF;
END
$verify_projection_repair_projection$;
