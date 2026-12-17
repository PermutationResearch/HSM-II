-- One ordered, hash-chained journal per company over its append-only ledgers.
--
-- Each aggregate already has its own immutable event stream, but nothing
-- ordered the company as a whole and nothing made those streams tamper
-- evident: a writer able to rewrite a ledger could delete rows and every
-- remaining row would still look valid. This migration adds:
--
--   * company_journal_pending: every insert into a journaled ledger enqueues
--     its identity and a digest of its exact contents, in the writer's own
--     transaction, so a pending row exists iff the event committed. Enqueueing
--     takes no shared lock, so the hot path is not serialized per company.
--   * company_journal_entries: a single sealer per company (Rust,
--     company_journal.rs, driven by the automation tick) moves pending rows
--     into a per-company sequence. entry_hash = sha256(prev_hash, seq,
--     source_table, source_id, entry_digest), so the journal is a hash chain.
--     The sealer then signs a checkpoint over the head
--     (company_ledger_checkpoints, stream 'company_journal').
--   * company_journal_seal / company_journal_verify_links /
--     company_journal_source_digest: SQL helpers for sealing and for audit.
--
-- History before this migration is not invented: each company's chain starts
-- with one baseline entry that commits to its per-ledger row counts as of the
-- migration. Entries store a digest, not a copy, of the source row; the
-- digest covers only the columns the row had when it was journaled
-- (entry_keys), so a later ADD COLUMN does not make old entries look tampered.

CREATE TABLE public.company_journal_pending (
    id            BIGSERIAL PRIMARY KEY,
    company_id    UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    source_table  TEXT NOT NULL,
    source_id     UUID NOT NULL,
    entry_keys    TEXT[] NOT NULL,
    entry_digest  TEXT NOT NULL,
    enqueued_at   TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX company_journal_pending_company_idx
    ON public.company_journal_pending(company_id, id);

CREATE TABLE public.company_journal_entries (
    company_id    UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    seq           BIGINT NOT NULL,
    source_table  TEXT NOT NULL,
    source_id     UUID,
    entry_keys    TEXT[] NOT NULL,
    entry_digest  TEXT NOT NULL,
    prev_hash     TEXT NOT NULL,
    entry_hash    TEXT NOT NULL,
    sealed_at     TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (company_id, seq),
    CONSTRAINT company_journal_entries_seq_chk CHECK (seq > 0),
    CONSTRAINT company_journal_entries_source_chk CHECK (
        (seq = 1 AND source_table = 'journal_baseline' AND source_id IS NULL)
        OR (seq > 1 AND source_table <> 'journal_baseline' AND source_id IS NOT NULL)
    ),
    CONSTRAINT company_journal_entries_hash_chk CHECK (
        entry_hash ~ '^[0-9a-f]{64}$' AND entry_digest ~ '^[0-9a-f]{64}$'
    )
);
CREATE UNIQUE INDEX company_journal_entries_source_uq
    ON public.company_journal_entries(company_id, source_table, source_id)
    WHERE source_id IS NOT NULL;

COMMENT ON TABLE public.company_journal_entries IS
    'Per-company hash chain over append-only ledgers. seq 1 is the migration baseline; entry_hash links every entry to its predecessor. Signed checkpoints over the head live in company_ledger_checkpoints (stream company_journal).';

-- The one definition of a link, used by the sealer and by verification.
CREATE OR REPLACE FUNCTION public.company_journal_link_hash(
    p_prev_hash TEXT,
    p_seq BIGINT,
    p_source_table TEXT,
    p_source_id UUID,
    p_entry_digest TEXT
) RETURNS TEXT
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT encode(sha256(convert_to(
        p_prev_hash || E'\n' || p_seq::text || E'\n' || p_source_table || E'\n'
        || COALESCE(p_source_id::text, '') || E'\n' || p_entry_digest,
        'UTF8')), 'hex')
$$;

-- Digest of a JSON object restricted to the given keys. jsonb text output is
-- deterministic for equal values, so the same row always digests the same.
CREATE OR REPLACE FUNCTION public.company_journal_digest(p_entry JSONB, p_keys TEXT[])
RETURNS TEXT
LANGUAGE sql
IMMUTABLE
PARALLEL SAFE
SET search_path = pg_catalog, public
AS $$
    SELECT encode(sha256(convert_to(COALESCE((
        SELECT jsonb_object_agg(item.key, item.value)
          FROM jsonb_each(p_entry) AS item
         WHERE item.key = ANY(p_keys)
    ), '{}'::jsonb)::text, 'UTF8')), 'hex')
$$;

CREATE OR REPLACE FUNCTION public.company_journal_enqueue()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_entry JSONB := to_jsonb(NEW);
    v_keys TEXT[];
BEGIN
    -- A ledger row without a company belongs to no company's journal.
    IF NEW.company_id IS NULL THEN
        RETURN NULL;
    END IF;
    SELECT array_agg(key ORDER BY key) INTO v_keys FROM jsonb_object_keys(v_entry) AS key;
    INSERT INTO public.company_journal_pending(
        company_id, source_table, source_id, entry_keys, entry_digest
    ) VALUES (
        NEW.company_id, TG_TABLE_NAME, NEW.id, v_keys,
        public.company_journal_digest(v_entry, v_keys)
    );
    RETURN NULL;
END
$$;

-- Entries are append-only. The company-erasure cascade is exempt by trigger
-- depth (the 20260730090000 idiom); a direct DELETE stays refused.
CREATE OR REPLACE FUNCTION public.company_journal_entries_forbid_mutation()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF TG_OP = 'DELETE' AND (
        pg_trigger_depth() > 1 OR NOT EXISTS (
            SELECT 1 FROM public.companies WHERE id = OLD.company_id
        )
    ) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'company_journal_entries is append-only; % is forbidden', TG_OP
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER company_journal_entries_append_only
    BEFORE UPDATE OR DELETE ON public.company_journal_entries
    FOR EACH ROW EXECUTE FUNCTION public.company_journal_entries_forbid_mutation();

CREATE OR REPLACE FUNCTION public.company_journal_entries_forbid_truncate()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
BEGIN
    RAISE EXCEPTION 'company_journal_entries cannot be truncated'
        USING ERRCODE = 'check_violation';
END
$$;

CREATE TRIGGER company_journal_entries_no_truncate
    BEFORE TRUNCATE ON public.company_journal_entries
    FOR EACH STATEMENT EXECUTE FUNCTION public.company_journal_entries_forbid_truncate();

-- Seal up to p_limit pending rows for one company onto its chain, in enqueue
-- order. One sealer per company at a time (advisory lock); concurrent writers
-- keep enqueueing. Returns the head after sealing.
CREATE OR REPLACE FUNCTION public.company_journal_seal(p_company_id UUID, p_limit INTEGER)
RETURNS TABLE(sealed INTEGER, head_seq BIGINT, head_hash TEXT)
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_seq BIGINT;
    v_hash TEXT;
    v_prev TEXT;
    v_count INTEGER := 0;
    pending_row RECORD;
BEGIN
    PERFORM pg_advisory_xact_lock(hashtextextended('company_journal:' || p_company_id::text, 0));
    SELECT entry.seq, entry.entry_hash INTO v_seq, v_hash
      FROM public.company_journal_entries AS entry
     WHERE entry.company_id = p_company_id
     ORDER BY entry.seq DESC
     LIMIT 1;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'company % has no journal baseline', p_company_id
            USING ERRCODE = 'check_violation';
    END IF;
    FOR pending_row IN
        SELECT pending.id, pending.source_table, pending.source_id,
               pending.entry_keys, pending.entry_digest
          FROM public.company_journal_pending AS pending
         WHERE pending.company_id = p_company_id
         ORDER BY pending.id
         LIMIT GREATEST(p_limit, 0)
         FOR UPDATE SKIP LOCKED
    LOOP
        v_seq := v_seq + 1;
        v_prev := v_hash;
        v_hash := public.company_journal_link_hash(
            v_hash, v_seq, pending_row.source_table, pending_row.source_id,
            pending_row.entry_digest);
        INSERT INTO public.company_journal_entries(
            company_id, seq, source_table, source_id, entry_keys, entry_digest,
            prev_hash, entry_hash
        ) VALUES (
            p_company_id, v_seq, pending_row.source_table, pending_row.source_id,
            pending_row.entry_keys, pending_row.entry_digest,
            v_prev,
            v_hash
        );
        DELETE FROM public.company_journal_pending WHERE id = pending_row.id;
        v_count := v_count + 1;
    END LOOP;
    sealed := v_count;
    head_seq := v_seq;
    head_hash := v_hash;
    RETURN NEXT;
END
$$;

-- Re-derive every link in [p_from_seq, p_to_seq]. Returns the first seq whose
-- prev_hash or entry_hash does not follow from its predecessor, or NULL.
CREATE OR REPLACE FUNCTION public.company_journal_verify_links(
    p_company_id UUID,
    p_from_seq BIGINT,
    p_to_seq BIGINT
) RETURNS BIGINT
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_expected_prev TEXT;
    v_expected_seq BIGINT := GREATEST(p_from_seq, 1);
    entry_row RECORD;
BEGIN
    IF v_expected_seq > 1 THEN
        SELECT entry.entry_hash INTO v_expected_prev
          FROM public.company_journal_entries AS entry
         WHERE entry.company_id = p_company_id AND entry.seq = v_expected_seq - 1;
        IF NOT FOUND THEN
            RETURN v_expected_seq - 1;
        END IF;
    END IF;
    FOR entry_row IN
        SELECT entry.*
          FROM public.company_journal_entries AS entry
         WHERE entry.company_id = p_company_id
           AND entry.seq BETWEEN v_expected_seq AND p_to_seq
         ORDER BY entry.seq
    LOOP
        IF entry_row.seq <> v_expected_seq THEN
            RETURN v_expected_seq;
        END IF;
        IF entry_row.seq > 1 AND entry_row.prev_hash IS DISTINCT FROM v_expected_prev THEN
            RETURN entry_row.seq;
        END IF;
        IF entry_row.entry_hash IS DISTINCT FROM public.company_journal_link_hash(
            entry_row.prev_hash, entry_row.seq, entry_row.source_table,
            entry_row.source_id, entry_row.entry_digest) THEN
            RETURN entry_row.seq;
        END IF;
        v_expected_prev := entry_row.entry_hash;
        v_expected_seq := v_expected_seq + 1;
    END LOOP;
    RETURN NULL;
END
$$;

-- The current digest of a journaled source row over the keys it was journaled
-- with, or NULL when the row is gone. A mismatch with entry_digest means the
-- ledger row was changed or removed after it was journaled.
CREATE OR REPLACE FUNCTION public.company_journal_source_digest(
    p_company_id UUID,
    p_source_table TEXT,
    p_source_id UUID,
    p_keys TEXT[]
) RETURNS TEXT
LANGUAGE plpgsql
STABLE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_entry JSONB;
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM public.company_journal_tables AS journaled
         WHERE journaled.table_name = p_source_table
    ) THEN
        RAISE EXCEPTION 'table % is not journaled', p_source_table
            USING ERRCODE = 'invalid_parameter_value';
    END IF;
    EXECUTE format(
        'SELECT to_jsonb(source) FROM public.%I AS source WHERE source.id = $1 AND source.company_id = $2',
        p_source_table)
       INTO v_entry
      USING p_source_id, p_company_id;
    IF v_entry IS NULL THEN
        RETURN NULL;
    END IF;
    RETURN public.company_journal_digest(v_entry, p_keys);
END
$$;

-- The journaled ledgers. A new append-only ledger joins the journal by being
-- added here in a later migration; tests/company_journal.rs fails when an
-- *_events table with a forbid-mutation guard is neither listed nor excluded.
CREATE TABLE public.company_journal_tables (
    table_name TEXT PRIMARY KEY,
    added_by_migration TEXT NOT NULL
);

DO $$
DECLARE
    v_table TEXT;
BEGIN
    FOREACH v_table IN ARRAY ARRAY[
        'agent_channel_moderation_events',
        'company_active_model_events',
        'company_agent_channel_membership_events',
        'company_agent_events',
        'company_agent_squad_events',
        'company_agent_squad_member_events',
        'company_analytics_query_approval_events',
        'company_approval_request_events',
        'company_autonomy_policy_events',
        'company_gateway_policy_events',
        'company_authority_events',
        'company_automation_job_events',
        'company_beads_projection_reconciliation_events',
        'company_configuration_events',
        'company_connector_account_events',
        'company_connector_oauth_state_events',
        'company_connector_session_events',
        'company_context_policy_events',
        'company_dri_assignment_events',
        'company_dsh_capability_adaptation_events',
        'company_gateway_events',
        'company_goal_events',
        'company_hitl_preference_events',
        'company_human_preference_events',
        'company_memory_edge_events',
        'company_memory_entry_events',
        'company_os_demo_events',
        'company_project_events',
        'company_reputation_events',
        'company_resilience_episode_events',
        'company_resilience_response_events',
        'company_review_annotation_events',
        'company_review_delivery_sync_events',
        'company_review_policy_version_events',
        'company_routine_events',
        'company_routine_run_events',
        'company_run_fork_branch_events',
        'company_run_fork_branch_execution_intent_events',
        'company_run_fork_events',
        'company_run_lifecycle_events',
        'company_runtime_daemon_events',
        'company_scenario_events',
        'company_shared_thread_session_events',
        'company_task_context_events',
        'company_task_metadata_events',
        'company_task_operational_events',
        'company_task_run_snapshot_events',
        'company_task_state_events',
        'company_template_adoption_events',
        'company_threshold_crossing_events',
        'company_tool_catalog_events',
        'company_tool_execution_events',
        'company_trigger_subscription_events',
        'company_ttsr_session_events',
        'company_wait_condition_events',
        'company_workflow_definition_promotion_events',
        'company_workflow_frame_events',
        'governance_events_stored',
        'hitl_override_events',
        'llm_gateway_events',
        'run_execution_events',
        'spend_events',
        'task_events'
    ] LOOP
        IF to_regclass('public.' || v_table) IS NULL THEN
            RAISE EXCEPTION 'journaled ledger % does not exist', v_table;
        END IF;
        INSERT INTO public.company_journal_tables(table_name, added_by_migration)
        VALUES (v_table, '20261001060000');
        EXECUTE format(
            'CREATE TRIGGER company_journal_enqueue AFTER INSERT ON public.%I '
            'FOR EACH ROW EXECUTE FUNCTION public.company_journal_enqueue()',
            v_table);
    END LOOP;
END
$$;

-- Baseline: seq 1 per company commits to how many rows each ledger held when
-- journaling began. Earlier rows are covered by the count, not individually.
DO $$
DECLARE
    v_table TEXT;
    v_counts JSONB;
    company_row RECORD;
BEGIN
    CREATE TEMP TABLE journal_baseline_counts(company_id UUID, table_name TEXT, row_count BIGINT)
        ON COMMIT DROP;
    FOR v_table IN SELECT table_name FROM public.company_journal_tables ORDER BY table_name LOOP
        EXECUTE format(
            'INSERT INTO journal_baseline_counts SELECT company_id, %L, count(*) '
            'FROM public.%I WHERE company_id IS NOT NULL GROUP BY company_id',
            v_table, v_table);
    END LOOP;
    FOR company_row IN SELECT id FROM public.companies ORDER BY id LOOP
        SELECT COALESCE(jsonb_object_agg(counts.table_name, counts.row_count), '{}'::jsonb)
          INTO v_counts
          FROM journal_baseline_counts AS counts
         WHERE counts.company_id = company_row.id;
        INSERT INTO public.company_journal_entries(
            company_id, seq, source_table, source_id, entry_keys, entry_digest,
            prev_hash, entry_hash
        ) VALUES (
            company_row.id, 1, 'journal_baseline', NULL, ARRAY['row_counts'],
            public.company_journal_digest(jsonb_build_object('row_counts', v_counts), ARRAY['row_counts']),
            repeat('0', 64),
            public.company_journal_link_hash(
                repeat('0', 64), 1, 'journal_baseline', NULL,
                public.company_journal_digest(jsonb_build_object('row_counts', v_counts), ARRAY['row_counts']))
        );
    END LOOP;
END
$$;

-- A company created after this migration gets its baseline at creation.
CREATE OR REPLACE FUNCTION public.company_journal_baseline_on_company_insert()
RETURNS trigger
LANGUAGE plpgsql
VOLATILE
SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
DECLARE
    v_digest TEXT := public.company_journal_digest(
        jsonb_build_object('row_counts', '{}'::jsonb), ARRAY['row_counts']);
BEGIN
    INSERT INTO public.company_journal_entries(
        company_id, seq, source_table, source_id, entry_keys, entry_digest,
        prev_hash, entry_hash
    ) VALUES (
        NEW.id, 1, 'journal_baseline', NULL, ARRAY['row_counts'], v_digest,
        repeat('0', 64),
        public.company_journal_link_hash(repeat('0', 64), 1, 'journal_baseline', NULL, v_digest)
    );
    RETURN NULL;
END
$$;

CREATE TRIGGER companies_journal_baseline
    AFTER INSERT ON public.companies
    FOR EACH ROW EXECUTE FUNCTION public.company_journal_baseline_on_company_insert();

REVOKE ALL ON public.company_journal_pending FROM PUBLIC;
REVOKE INSERT, UPDATE, DELETE, TRUNCATE ON public.company_journal_entries FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_journal_seal(UUID, INTEGER) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.company_journal_source_digest(UUID, TEXT, UUID, TEXT[]) FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_runtime') THEN
        GRANT SELECT ON public.company_journal_entries, public.company_journal_tables
            TO hsm_company_runtime;
        GRANT SELECT ON public.company_journal_pending TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION
            public.company_journal_seal(UUID, INTEGER),
            public.company_journal_verify_links(UUID, BIGINT, BIGINT),
            public.company_journal_source_digest(UUID, TEXT, UUID, TEXT[]),
            public.company_journal_link_hash(TEXT, BIGINT, TEXT, UUID, TEXT),
            public.company_journal_digest(JSONB, TEXT[])
            TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'hsm_company_readonly') THEN
        GRANT SELECT ON public.company_journal_entries, public.company_journal_tables
            TO hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION
            public.company_journal_verify_links(UUID, BIGINT, BIGINT),
            public.company_journal_source_digest(UUID, TEXT, UUID, TEXT[]),
            public.company_journal_link_hash(TEXT, BIGINT, TEXT, UUID, TEXT),
            public.company_journal_digest(JSONB, TEXT[])
            TO hsm_company_readonly;
    END IF;
END
$$;
