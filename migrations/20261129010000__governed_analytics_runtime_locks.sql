-- Registry runtime authority is SELECT + INSERT, not UPDATE. PostgreSQL row
-- locking reads need UPDATE privilege, so the original SECURITY INVOKER guards
-- could not run under the production runtime lane. Serialize each registry
-- write with the same transaction-local company authority lock as the HTTP
-- runtime. Approval transitions and receipt publication take this exact lock
-- before reading the current event. Existing FK, RLS and append-only guards
-- remain in force; no role or table privilege is widened.

CREATE OR REPLACE FUNCTION public.company_analytics_query_version_insert_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    latest_version INTEGER;
    latest_id UUID;
BEGIN
    PERFORM pg_advisory_xact_lock(hashtextextended(NEW.company_id::text, 7046029254386353131));
    PERFORM id FROM company_analytics_query_definitions
     WHERE company_id = NEW.company_id AND id = NEW.definition_id;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'analytics query definition does not exist in this company'
            USING ERRCODE = 'foreign_key_violation';
    END IF;

    SELECT version, id INTO latest_version, latest_id
      FROM company_analytics_query_versions
     WHERE company_id = NEW.company_id AND definition_id = NEW.definition_id
     ORDER BY version DESC
     LIMIT 1;
    IF latest_version IS NULL THEN
        IF NEW.version <> 1 OR NEW.predecessor_id IS NOT NULL THEN
            RAISE EXCEPTION 'first analytics query version must be version 1 with no predecessor'
                USING ERRCODE = 'check_violation';
        END IF;
    ELSIF NEW.version <> latest_version + 1 OR NEW.predecessor_id IS DISTINCT FROM latest_id THEN
        RAISE EXCEPTION 'analytics query versions must form one monotonic predecessor chain'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_analytics_query_approval_transition_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    current_status TEXT;
    current_sequence INTEGER;
BEGIN
    PERFORM pg_advisory_xact_lock(hashtextextended(NEW.company_id::text, 7046029254386353131));
    PERFORM id FROM company_analytics_query_versions
     WHERE company_id = NEW.company_id
       AND definition_id = NEW.definition_id
       AND id = NEW.version_id;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'analytics query version does not exist in this company'
            USING ERRCODE = 'foreign_key_violation';
    END IF;

    SELECT status, sequence INTO current_status, current_sequence
      FROM company_analytics_query_approval_events
     WHERE company_id = NEW.company_id
       AND definition_id = NEW.definition_id
       AND version_id = NEW.version_id
     ORDER BY sequence DESC
     LIMIT 1;

    IF current_status IS NULL THEN
        IF NEW.status <> 'draft' THEN
            RAISE EXCEPTION 'the first analytics query approval event must be draft'
                USING ERRCODE = 'check_violation';
        END IF;
        NEW.sequence := 1;
    ELSIF current_status = 'draft' AND NEW.status IN ('approved', 'rejected') THEN
        NEW.sequence := current_sequence + 1;
    ELSIF current_status = 'approved' AND NEW.status = 'retired' THEN
        NEW.sequence := current_sequence + 1;
    ELSE
        RAISE EXCEPTION 'invalid analytics query approval transition from % to %',
            current_status, NEW.status USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_analytics_execution_current_approval_guard()
RETURNS trigger
LANGUAGE plpgsql
SECURITY INVOKER
SET search_path = pg_catalog, public
AS $$
DECLARE
    current_event_id UUID;
    current_sequence INTEGER;
    current_status TEXT;
BEGIN
    PERFORM pg_advisory_xact_lock(hashtextextended(NEW.company_id::text, 7046029254386353131));
    PERFORM id FROM company_analytics_query_versions
     WHERE company_id = NEW.company_id
       AND definition_id = NEW.query_definition_id
       AND id = NEW.query_version_id;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'analytics query version does not exist in this company'
            USING ERRCODE = 'foreign_key_violation';
    END IF;

    SELECT id, sequence, status
      INTO current_event_id, current_sequence, current_status
      FROM company_analytics_query_approval_events
     WHERE company_id = NEW.company_id
       AND definition_id = NEW.query_definition_id
       AND version_id = NEW.query_version_id
     ORDER BY sequence DESC
     LIMIT 1;

    IF current_status IS DISTINCT FROM 'approved'
       OR current_event_id IS DISTINCT FROM NEW.approval_event_id
       OR current_sequence IS DISTINCT FROM NEW.approval_sequence THEN
        RAISE EXCEPTION 'analytics execution receipt requires the current approved query event'
            USING ERRCODE = 'check_violation';
    END IF;
    RETURN NEW;
END
$$;

COMMENT ON FUNCTION public.company_analytics_query_version_insert_guard() IS
    'Serializes immutable version creation using the canonical company authority lock; requires no table UPDATE privilege.';
COMMENT ON FUNCTION public.company_analytics_query_approval_transition_guard() IS
    'Serializes the approval lifecycle with execution receipts using the canonical company authority lock; remains SECURITY INVOKER.';
COMMENT ON FUNCTION public.company_analytics_execution_current_approval_guard() IS
    'Checks the current approval under the same company authority lock as review; retains the SELECT/INSERT-only runtime grant.';
