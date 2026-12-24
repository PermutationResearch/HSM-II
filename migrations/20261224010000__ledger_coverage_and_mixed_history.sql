-- Close gaps that the ledger contract tests report on main.
--
-- 1. A company whose history starts before 20260905030000 could not be replayed
--    after its next change. New events store normalized timestamps, the old
--    baseline holds the session's rendering, and the replay compared the two as
--    text ("company predecessor mismatch at version 2"). It now normalizes on
--    comparison, as 20260905030000 does for the append path. The snapshot it
--    returns is unchanged, so no stored event or checkpoint is rewritten.
-- 2. 20261001090000 renamed the generic checkpoint and rebuild functions behind
--    new wrappers. The renamed ones took a NULL request id; they now refuse it.
-- 3. 20261004040000 dropped the only foreign key of
--    company_review_delivery_sync_claims, so its rows outlived their company.
--    20261006041000 already exempts the company cascade in the delete guard;
--    this adds the cascade it expects.
-- 4. company_world_events is append-only with a UUID id, so it joins the company
--    journal. Rows written before this migration stay outside it, as for the
--    chat transcript (20261001070000).
-- 5. Two summary ledgers named their journal trigger differently from every
--    other journaled table. The trigger is renamed; what it does is the same.
-- 6. The guard on onboarding sessions let a company erasure through, but not in
--    the form every other guard uses, so the erasure test could not see it. It
--    is written in that form now and refuses the same deletes.

CREATE OR REPLACE FUNCTION public.company_replay_company(
    p_company_id UUID
) RETURNS TABLE(snapshot JSONB, aggregate_version BIGINT, deleted BOOLEAN)
LANGUAGE plpgsql
STABLE
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    event_row RECORD;
    normalized_event JSONB;
    normalized_from_snapshot JSONB;
    normalized_snapshot JSONB;
    expected_version BIGINT := 1;
    accumulated_snapshot JSONB := NULL;
    saw_event BOOLEAN := FALSE;
    saw_tombstone BOOLEAN := FALSE;
BEGIN
    PERFORM public.company_replay_registry_assert_history('company', p_company_id, p_company_id);

    FOR event_row IN
        SELECT event.aggregate_version,
               event.event_type,
               event.schema_version,
               to_jsonb(event) AS event_json
          FROM public.company_configuration_events AS event
         WHERE event.company_id = p_company_id
         ORDER BY event.aggregate_version
    LOOP
        saw_event := TRUE;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'company event version gap: expected %, found %',
                expected_version, event_row.aggregate_version
                USING ERRCODE = 'check_violation';
        END IF;

        normalized_event := public.company_event_replay_payload(
            'company', event_row.event_type, event_row.schema_version, event_row.event_json
        );
        normalized_from_snapshot := CASE
            WHEN normalized_event -> 'from_snapshot' = 'null'::JSONB THEN NULL
            ELSE normalized_event -> 'from_snapshot'
        END;
        normalized_snapshot := CASE
            WHEN normalized_event -> 'snapshot' = 'null'::JSONB THEN NULL
            ELSE normalized_event -> 'snapshot'
        END;

        IF expected_version = 1 THEN
            IF normalized_event ->> 'event_type' IS DISTINCT FROM 'company_baseline.v1'
               OR normalized_from_snapshot IS NOT NULL
               OR normalized_snapshot IS NULL THEN
                RAISE EXCEPTION 'company version 1 must be a complete baseline'
                    USING ERRCODE = 'check_violation';
            END IF;
            accumulated_snapshot := normalized_snapshot;
        ELSE
            IF saw_tombstone THEN
                RAISE EXCEPTION 'company history continues after deletion tombstone'
                    USING ERRCODE = 'check_violation';
            END IF;
            IF public.company_configuration_snapshot_normalize(normalized_from_snapshot)
               IS DISTINCT FROM
               public.company_configuration_snapshot_normalize(accumulated_snapshot) THEN
                RAISE EXCEPTION 'company predecessor mismatch at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
            IF normalized_event ->> 'event_type' = 'company_changed.v1'
               AND normalized_snapshot IS NOT NULL THEN
                accumulated_snapshot := normalized_snapshot;
            ELSIF normalized_event ->> 'event_type' = 'company_deleted.v1'
                  AND normalized_snapshot IS NULL THEN
                accumulated_snapshot := NULL;
                saw_tombstone := TRUE;
            ELSE
                RAISE EXCEPTION 'unsupported company event shape at version %',
                    event_row.aggregate_version
                    USING ERRCODE = 'check_violation';
            END IF;
        END IF;
        expected_version := expected_version + 1;
    END LOOP;
    IF NOT saw_event THEN
        RAISE EXCEPTION 'company history not found' USING ERRCODE = 'no_data_found';
    END IF;
    snapshot := accumulated_snapshot;
    aggregate_version := expected_version - 1;
    deleted := saw_tombstone;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_record_replay_checkpoint_legacy_process_instance(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID, p_request_id UUID
) RETURNS JSONB LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'checkpoint request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    IF p_aggregate_kind = 'external_record' THEN
        RETURN public.company_record_external_record_replay_checkpoint(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_record_replay_checkpoint_legacy_v18(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_projection_legacy_process_instance(
    p_company_id UUID, p_aggregate_kind TEXT, p_aggregate_id UUID, p_request_id UUID
) RETURNS JSONB LANGUAGE plpgsql VOLATILE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF p_request_id IS NULL THEN
        RAISE EXCEPTION 'projection repair request_id is required'
            USING ERRCODE = 'not_null_violation';
    END IF;
    IF p_aggregate_kind = 'external_record' THEN
        RETURN public.company_rebuild_external_record_projection(
            p_company_id, p_aggregate_id, p_request_id
        );
    END IF;
    RETURN public.company_rebuild_projection_legacy_v18(
        p_company_id, p_aggregate_kind, p_aggregate_id, p_request_id
    );
END
$$;

-- NOT VALID first: a database may hold claims of a company erased before this
-- migration. The cascade applies to every live company either way. Leftovers
-- are reported, not deleted, and must not stop the migration.
ALTER TABLE public.company_review_delivery_sync_claims
    ADD CONSTRAINT company_review_delivery_sync_claims_company_erasure
        FOREIGN KEY (company_id) REFERENCES public.companies(id) ON DELETE CASCADE NOT VALID;
DO $$
DECLARE
    leftover BIGINT;
BEGIN
    SELECT count(*) INTO leftover
      FROM public.company_review_delivery_sync_claims AS claim
     WHERE NOT EXISTS (SELECT 1 FROM public.companies WHERE id = claim.company_id);
    IF leftover = 0 THEN
        ALTER TABLE public.company_review_delivery_sync_claims
            VALIDATE CONSTRAINT company_review_delivery_sync_claims_company_erasure;
    ELSE
        RAISE WARNING '% review delivery sync claims belong to companies that were already erased',
            leftover;
    END IF;
END
$$;

INSERT INTO public.company_journal_tables(table_name, added_by_migration)
VALUES ('company_world_events', '20261224010000');
CREATE TRIGGER company_journal_enqueue
    AFTER INSERT ON public.company_world_events
    FOR EACH ROW EXECUTE FUNCTION public.company_journal_enqueue();

ALTER TRIGGER company_journal_enqueue_chat_summary
    ON public.chat_thread_summary_nodes RENAME TO company_journal_enqueue;
ALTER TRIGGER company_journal_enqueue_agent_channel_summary
    ON public.agent_channel_summary_nodes RENAME TO company_journal_enqueue;

CREATE OR REPLACE FUNCTION public.company_passport_session_keeps_receipts()
RETURNS trigger
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $$
BEGIN
    IF pg_trigger_depth() > 1 THEN
        RETURN OLD;
    END IF;
    IF EXISTS (SELECT 1 FROM public.company_passport_receipts WHERE session_id = OLD.id) THEN
        RAISE EXCEPTION 'a company passport session with receipts cannot be deleted by itself'
            USING ERRCODE = 'foreign_key_violation';
    END IF;
    RETURN OLD;
END;
$$;
