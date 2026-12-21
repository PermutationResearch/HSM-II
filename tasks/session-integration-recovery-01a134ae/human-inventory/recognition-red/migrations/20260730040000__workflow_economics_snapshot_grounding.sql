-- Snapshot grounding for workflow-economics evidence snapshots
-- (hsm-scenario-lab-workflow-economics-6jr.10 review finding I-2).
--
-- The snapshots table is the root numeric evidence every economics
-- calculation reads, yet it previously accepted any internally-consistent row.
-- This guard recomputes the aggregate counts from the source-guarded
-- run-event ledger inside the insert transaction and refuses a snapshot whose
-- claimed evidence does not ground to real events, closing the "mint a
-- self-consistent forged snapshot" path for every writer, including the
-- runtime role.
--
-- The recomputation deliberately mirrors
-- src/company_os/workflow_economics/evidence.rs::assemble_evidence. If the
-- Rust aggregation ever changes without this guard changing, inserts fail
-- closed (loudly) rather than accepting divergent evidence.

CREATE OR REPLACE FUNCTION workflow_economics_snapshot_grounding_guard() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
    claimed_outcomes JSONB := COALESCE(NEW.evidence->'outcomes','[]'::jsonb);
    claimed_spend    JSONB := COALESCE(NEW.evidence->'spend','[]'::jsonb);
    actual           RECORD;
    ungrounded       BIGINT;
    spend_unresolved BIGINT;
    spend_mixed_unit BIGINT;
    spend_acceptable BIGINT;
BEGIN
    WITH events AS (
        SELECT id,task_id,run_id,terminal_generation,event_kind,occurred_at
          FROM company_workflow_economics_run_events
         WHERE company_id = NEW.company_id
           AND workflow_id = NEW.workflow_id
           AND workflow_version = NEW.workflow_version
           AND occurred_at >= NEW.starts_at AND occurred_at < NEW.ends_at
           AND occurred_at <= NEW.as_of AND recorded_at <= NEW.as_of
    ),
    reopened AS (
        SELECT DISTINCT task_id, terminal_generation
          FROM events WHERE event_kind = 'reopened'
    ),
    latest_terminal AS (
        SELECT DISTINCT ON (e.task_id, e.terminal_generation) e.*
          FROM events e
         WHERE e.event_kind IN ('terminal_success','terminal_failure','cancelled')
           AND NOT EXISTS (
               SELECT 1 FROM reopened r
                WHERE r.task_id = e.task_id
                  AND r.terminal_generation = e.terminal_generation)
         ORDER BY e.task_id, e.terminal_generation, e.occurred_at DESC, e.id DESC
    ),
    attempted AS (
        SELECT DISTINCT run_id FROM events WHERE event_kind = 'attempt_started'
    ),
    terminal_runs AS (
        SELECT DISTINCT run_id FROM latest_terminal
    )
    SELECT
        (SELECT count(DISTINCT run_id) FROM events WHERE event_kind='admitted')   AS admitted,
        (SELECT count(*) FROM attempted)                                          AS attempted,
        (SELECT count(*) FROM latest_terminal)                                    AS terminal,
        (SELECT count(*) FROM latest_terminal WHERE event_kind='terminal_success') AS successful,
        (SELECT count(*) FROM latest_terminal WHERE event_kind='terminal_failure') AS failed,
        (SELECT count(*) FROM latest_terminal WHERE event_kind='cancelled')       AS cancelled,
        (SELECT count(DISTINCT run_id) FROM events WHERE event_kind='retry')      AS retried,
        (SELECT count(DISTINCT run_id) FROM events WHERE event_kind='recovery')   AS recovered,
        (SELECT count(DISTINCT run_id) FROM events WHERE event_kind='reconciled') AS reconciled,
        (SELECT count(*) FROM reopened)                                           AS reopened_generations,
        (SELECT count(*) FROM attempted a
          WHERE NOT EXISTS (SELECT 1 FROM terminal_runs t WHERE t.run_id=a.run_id)) AS censored,
        (SELECT coalesce(array_agg(run_id),'{}') FROM terminal_runs)               AS terminal_run_ids
      INTO actual;

    IF (NEW.evidence->>'admitted_runs')::bigint         IS DISTINCT FROM actual.admitted
       OR (NEW.evidence->>'attempted_runs')::bigint     IS DISTINCT FROM actual.attempted
       OR (NEW.evidence->>'terminal_runs')::bigint      IS DISTINCT FROM actual.terminal
       OR (NEW.evidence->>'successful_runs')::bigint    IS DISTINCT FROM actual.successful
       OR (NEW.evidence->>'failed_runs')::bigint        IS DISTINCT FROM actual.failed
       OR (NEW.evidence->>'cancelled_runs')::bigint     IS DISTINCT FROM actual.cancelled
       OR (NEW.evidence->>'retried_runs')::bigint       IS DISTINCT FROM actual.retried
       OR (NEW.evidence->>'recovered_runs')::bigint     IS DISTINCT FROM actual.recovered
       OR (NEW.evidence->>'reconciled_runs')::bigint    IS DISTINCT FROM actual.reconciled
       OR (NEW.evidence->>'reopened_generations')::bigint IS DISTINCT FROM actual.reopened_generations
       OR (NEW.evidence->>'censored_runs')::bigint      IS DISTINCT FROM actual.censored
    THEN
        RAISE EXCEPTION
            'snapshot evidence counts do not match the run-event ledger for workflow % window [% .. %) as of %',
            NEW.workflow_id, NEW.starts_at, NEW.ends_at, NEW.as_of
            USING ERRCODE = '23514';
    END IF;

    IF jsonb_array_length(claimed_outcomes) IS DISTINCT FROM actual.terminal THEN
        RAISE EXCEPTION 'snapshot outcome lineage length does not match its terminal count'
            USING ERRCODE = '23514';
    END IF;
    IF (SELECT count(DISTINCT elem->>'event_id')
          FROM jsonb_array_elements(claimed_outcomes) elem)
       IS DISTINCT FROM jsonb_array_length(claimed_outcomes)::bigint THEN
        RAISE EXCEPTION 'snapshot outcome lineage repeats an event'
            USING ERRCODE = '23514';
    END IF;

    SELECT count(*) INTO ungrounded
      FROM jsonb_array_elements(claimed_outcomes) elem
     WHERE NOT EXISTS (
        SELECT 1 FROM company_workflow_economics_run_events e
         WHERE e.company_id = NEW.company_id
           AND e.id = (elem->>'event_id')::uuid
           AND e.workflow_id = NEW.workflow_id
           AND e.workflow_version = NEW.workflow_version
           AND e.task_id = (elem->>'task_id')::uuid
           AND e.run_id = (elem->>'run_id')::uuid
           AND e.terminal_generation = (elem->>'terminal_generation')::bigint
           AND e.source_table = elem->>'source_table'
           AND e.source_id = (elem->>'source_id')::uuid
           AND e.source_digest = elem->>'source_digest'
           AND e.event_kind IN ('terminal_success','terminal_failure','cancelled')
           -- The claimed labels must be the matched event's own labels, so a
           -- real failure cannot be presented as a success in cited lineage.
           AND e.event_kind = CASE WHEN elem->>'outcome' = 'cancelled'
                                   THEN 'cancelled'
                                   ELSE 'terminal_' || (elem->>'outcome') END
           AND coalesce(e.outcome_code,'') = coalesce(elem->>'outcome_code','')
           AND e.occurred_at = (elem->>'occurred_at')::timestamptz
           AND (elem->>'reconciled')::boolean = EXISTS (
               SELECT 1 FROM company_workflow_economics_run_events r
                WHERE r.company_id = NEW.company_id
                  AND r.workflow_id = NEW.workflow_id
                  AND r.workflow_version = NEW.workflow_version
                  AND r.event_kind = 'reconciled'
                  AND r.task_id = e.task_id
                  AND r.terminal_generation = e.terminal_generation
                  AND r.occurred_at >= NEW.starts_at AND r.occurred_at < NEW.ends_at
                  AND r.occurred_at <= NEW.as_of AND r.recorded_at <= NEW.as_of)
           AND e.occurred_at >= NEW.starts_at AND e.occurred_at < NEW.ends_at
           AND e.occurred_at <= NEW.as_of AND e.recorded_at <= NEW.as_of
           -- The cited event must be the definitive (latest) terminal for its
           -- task/generation, so a superseded duplicate cannot be presented
           -- as the outcome while the counts stay ledger-true.
           AND NOT EXISTS (
               SELECT 1 FROM company_workflow_economics_run_events newer
                WHERE newer.company_id = NEW.company_id
                  AND newer.workflow_id = NEW.workflow_id
                  AND newer.workflow_version = NEW.workflow_version
                  AND newer.task_id = e.task_id
                  AND newer.terminal_generation = e.terminal_generation
                  AND newer.event_kind IN ('terminal_success','terminal_failure','cancelled')
                  AND newer.occurred_at >= NEW.starts_at AND newer.occurred_at < NEW.ends_at
                  AND newer.occurred_at <= NEW.as_of AND newer.recorded_at <= NEW.as_of
                  AND (newer.occurred_at, newer.id) > (e.occurred_at, e.id)));
    IF ungrounded > 0 THEN
        RAISE EXCEPTION
            'snapshot outcome lineage does not ground to the run-event ledger (% ungrounded)',
            ungrounded
            USING ERRCODE = '23514';
    END IF;

    -- Spend classification mirrors assemble_evidence's exclusion precedence:
    -- non_definitive_run, task_identity_mismatch, unresolved_agent_identity,
    -- mixed_unit, then the digest check. The digest itself cannot be
    -- recomputed in SQL, so accepted-or-digest-mismatch is one class here; a
    -- forger hiding an omission behind the digest counter makes the snapshot
    -- visibly mismatch-poisoned, which downstream refuses to use for spend.
    WITH classified AS (
        SELECT link.id AS link_id,
               CASE WHEN NOT (event.run_id = ANY(actual.terminal_run_ids)) THEN 'non_definitive_run'
                    WHEN spend.task_id IS DISTINCT FROM event.task_id THEN 'task_identity_mismatch'
                    WHEN spend.agent_identity_status = 'unresolved' THEN 'unresolved_agent_identity'
                    WHEN lower(spend.unit) <> lower(NEW.reporting_currency) THEN 'mixed_unit'
                    ELSE 'accepted_or_digest' END AS code
          FROM company_workflow_economics_spend_links link
          JOIN company_workflow_economics_run_events event
            ON event.company_id = link.company_id AND event.id = link.run_event_id
          JOIN spend_events spend
            ON spend.company_id = link.company_id AND spend.id = link.spend_event_id
         WHERE link.company_id = NEW.company_id
           AND event.workflow_id = NEW.workflow_id
           AND event.workflow_version = NEW.workflow_version
           AND event.occurred_at >= NEW.starts_at AND event.occurred_at < NEW.ends_at
           AND event.recorded_at <= NEW.as_of AND link.recorded_at <= NEW.as_of
           AND link.occurred_at <= NEW.as_of AND spend.created_at <= NEW.as_of
    )
    SELECT
        count(*) FILTER (WHERE code = 'unresolved_agent_identity'),
        count(*) FILTER (WHERE code = 'mixed_unit'),
        count(*) FILTER (WHERE code = 'accepted_or_digest')
      INTO spend_unresolved, spend_mixed_unit, spend_acceptable
      FROM classified;

    IF (NEW.quality->>'unresolved_spend_count')::bigint IS DISTINCT FROM spend_unresolved
       OR (NEW.quality->>'mixed_unit_spend_count')::bigint IS DISTINCT FROM spend_mixed_unit
       OR jsonb_array_length(claimed_spend)::bigint
          + (NEW.quality->>'source_digest_mismatch_count')::bigint
          IS DISTINCT FROM spend_acceptable
    THEN
        RAISE EXCEPTION
            'snapshot spend quality counters do not match the spend ledger'
            USING ERRCODE = '23514';
    END IF;

    SELECT count(*) INTO ungrounded
      FROM jsonb_array_elements(claimed_spend) elem
     WHERE NOT EXISTS (
        SELECT 1
          FROM company_workflow_economics_spend_links link
          JOIN company_workflow_economics_run_events event
            ON event.company_id = link.company_id AND event.id = link.run_event_id
          JOIN spend_events spend
            ON spend.company_id = link.company_id AND spend.id = link.spend_event_id
         WHERE link.company_id = NEW.company_id
           AND link.id = (elem->>'link_id')::uuid
           AND spend.id = (elem->>'spend_event_id')::uuid
           AND event.task_id = (elem->>'task_id')::uuid
           AND event.run_id = (elem->>'run_id')::uuid
           AND event.workflow_id = NEW.workflow_id
           AND event.workflow_version = NEW.workflow_version
           AND event.occurred_at >= NEW.starts_at AND event.occurred_at < NEW.ends_at
           AND event.recorded_at <= NEW.as_of AND link.recorded_at <= NEW.as_of
           AND link.occurred_at <= NEW.as_of AND spend.created_at <= NEW.as_of
           -- Classification: only spend attributable to a definitive terminal
           -- run, with resolved identity and the reporting currency, may be
           -- presented as accepted lineage.
           AND event.run_id = ANY(actual.terminal_run_ids)
           AND spend.task_id IS NOT DISTINCT FROM event.task_id
           AND spend.agent_identity_status <> 'unresolved'
           AND lower(spend.unit) = lower(NEW.reporting_currency)
           AND elem->>'currency' = NEW.reporting_currency
           -- Numeric equality: the wire text can differ in trailing-zero
           -- scale ("2" vs "2.0000") while the value is identical; the link
           -- source digest binds the exact canonical text.
           AND spend.amount = (elem->>'amount')::numeric);
    IF ungrounded > 0 THEN
        RAISE EXCEPTION
            'snapshot spend lineage does not ground to the spend ledger (% ungrounded)',
            ungrounded
            USING ERRCODE = '23514';
    END IF;

    IF (NEW.quality->>'outcome_source_count')::bigint IS DISTINCT FROM actual.terminal
       OR (NEW.quality->>'spend_source_count')::bigint
          IS DISTINCT FROM jsonb_array_length(claimed_spend)::bigint THEN
        RAISE EXCEPTION 'snapshot quality source counts do not match its evidence'
            USING ERRCODE = '23514';
    END IF;

    RETURN NEW;
END;
$$;

-- Consistent with the other economics guard functions: not callable directly.
REVOKE ALL ON FUNCTION workflow_economics_snapshot_grounding_guard() FROM PUBLIC;
REVOKE ALL ON FUNCTION workflow_economics_recorded_at_guard() FROM PUBLIC;

CREATE TRIGGER workflow_economics_snapshot_grounding_guard
    BEFORE INSERT ON company_workflow_economics_snapshots
    FOR EACH ROW EXECUTE FUNCTION workflow_economics_snapshot_grounding_guard();
