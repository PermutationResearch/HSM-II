-- The execution-intent state machine is also a projection.  Its durable
-- dispatch/bind/fail transitions are captured as complete immutable snapshots
-- so recovery can replay the exact intent rather than trusting the latest row.

CREATE TABLE public.company_run_fork_branch_execution_intent_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    intent_id         UUID NOT NULL,
    aggregate_version BIGINT NOT NULL CHECK (aggregate_version > 0),
    event_type        TEXT NOT NULL,
    schema_version    SMALLINT NOT NULL DEFAULT 1 CHECK (schema_version = 1),
    from_snapshot     JSONB,
    snapshot          JSONB,
    actor             TEXT NOT NULL CHECK (char_length(btrim(actor)) BETWEEN 1 AND 256),
    reason            TEXT,
    source_revision   TEXT,
    causation_id      UUID,
    correlation_id    UUID,
    idempotency_key   TEXT,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CONSTRAINT company_run_fork_intent_events_type_chk CHECK (
        event_type IN ('run_fork_branch_execution_intent_baseline.v1',
                       'run_fork_branch_execution_intent_changed.v1',
                       'run_fork_branch_execution_intent_deleted.v1')
    ),
    CONSTRAINT company_run_fork_intent_events_shape_chk CHECK (
        (event_type = 'run_fork_branch_execution_intent_baseline.v1'
            AND aggregate_version = 1 AND from_snapshot IS NULL AND snapshot IS NOT NULL)
        OR
        (event_type = 'run_fork_branch_execution_intent_changed.v1'
            AND aggregate_version > 1 AND from_snapshot IS NOT NULL AND snapshot IS NOT NULL
            AND from_snapshot IS DISTINCT FROM snapshot)
        OR
        (event_type = 'run_fork_branch_execution_intent_deleted.v1'
            AND aggregate_version > 1 AND from_snapshot IS NOT NULL AND snapshot IS NULL)
    ),
    CONSTRAINT company_run_fork_intent_events_snapshot_chk CHECK (
        (from_snapshot IS NULL OR jsonb_typeof(from_snapshot) = 'object')
        AND (snapshot IS NULL OR (jsonb_typeof(snapshot) = 'object'
            AND snapshot ? 'id' AND snapshot ? 'company_id'))
    ),
    CONSTRAINT company_run_fork_intent_events_idempotency_chk CHECK (
        idempotency_key IS NULL OR char_length(btrim(idempotency_key)) BETWEEN 1 AND 512
    ),
    CONSTRAINT company_run_fork_intent_events_version_uq
        UNIQUE (company_id, intent_id, aggregate_version)
);

CREATE INDEX company_run_fork_intent_events_replay_idx
    ON public.company_run_fork_branch_execution_intent_events(company_id,intent_id,aggregate_version);
CREATE UNIQUE INDEX company_run_fork_intent_events_idempotency_uq
    ON public.company_run_fork_branch_execution_intent_events(company_id,idempotency_key)
    WHERE idempotency_key IS NOT NULL;

INSERT INTO public.company_run_fork_branch_execution_intent_events(
    company_id,intent_id,aggregate_version,event_type,snapshot,actor,reason,source_revision
)
SELECT intent.company_id,intent.id,1,
       'run_fork_branch_execution_intent_baseline.v1',to_jsonb(intent),
       'migration:20260809175000','migration boundary baseline','20260809175000'
  FROM public.company_os_run_fork_branch_execution_intents intent
 ORDER BY intent.company_id,intent.id;

CREATE OR REPLACE FUNCTION public.company_run_fork_intent_event_provenance_before_insert()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
DECLARE raw_causation TEXT := NULLIF(current_setting('hsm.event_causation_id',true),'');
    raw_correlation TEXT := NULLIF(current_setting('hsm.event_correlation_id',true),'');
    raw_idempotency TEXT := NULLIF(btrim(current_setting('hsm.event_idempotency_key',true)),'');
BEGIN
    IF NEW.causation_id IS NULL AND raw_causation IS NOT NULL THEN NEW.causation_id:=raw_causation::UUID; END IF;
    IF NEW.correlation_id IS NULL AND raw_correlation IS NOT NULL THEN NEW.correlation_id:=raw_correlation::UUID; END IF;
    IF NEW.idempotency_key IS NULL AND raw_idempotency IS NOT NULL THEN NEW.idempotency_key:=raw_idempotency;
    ELSIF NEW.idempotency_key IS NOT NULL THEN NEW.idempotency_key:=btrim(NEW.idempotency_key); END IF;
    IF NOT EXISTS (SELECT 1 FROM public.company_event_schema_registry schema
        WHERE schema.aggregate_kind='run_fork_branch_execution_intent'
          AND schema.event_type=NEW.event_type AND schema.schema_version=NEW.schema_version) THEN
        RAISE EXCEPTION 'unsupported immutable execution-intent event schema: %, %',NEW.event_type,NEW.schema_version USING ERRCODE='check_violation';
    END IF;
    RETURN NEW;
END
$$;
CREATE TRIGGER company_run_fork_intent_events_provenance_before_insert
BEFORE INSERT ON public.company_run_fork_branch_execution_intent_events
FOR EACH ROW EXECUTE FUNCTION public.company_run_fork_intent_event_provenance_before_insert();
CREATE TRIGGER company_run_fork_intent_events_append_only
BEFORE UPDATE OR DELETE ON public.company_run_fork_branch_execution_intent_events
FOR EACH ROW EXECUTE FUNCTION public.company_run_fork_events_forbid_mutation();

CREATE OR REPLACE FUNCTION public.company_run_fork_execution_intent_append_transition(
    p_company_id UUID,p_intent_id UUID,p_from_snapshot JSONB,p_to_snapshot JSONB
) RETURNS VOID LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
DECLARE previous_event RECORD;
BEGIN
    IF public.company_projection_rebuild_authorized('run_fork_branch_execution_intent') THEN RETURN; END IF;
    IF p_to_snapshot IS NOT DISTINCT FROM p_from_snapshot THEN RETURN; END IF;
    SELECT event.aggregate_version,event.snapshot,event.event_type INTO previous_event
      FROM public.company_run_fork_branch_execution_intent_events event
     WHERE event.company_id=p_company_id AND event.intent_id=p_intent_id
     ORDER BY event.aggregate_version DESC LIMIT 1 FOR UPDATE;
    IF NOT FOUND OR previous_event.event_type='run_fork_branch_execution_intent_deleted.v1'
       OR previous_event.snapshot IS DISTINCT FROM p_from_snapshot THEN
        RAISE EXCEPTION 'execution-intent projection drifted before transition' USING ERRCODE='check_violation';
    END IF;
    INSERT INTO public.company_run_fork_branch_execution_intent_events(
        company_id,intent_id,aggregate_version,event_type,from_snapshot,snapshot,actor,reason,source_revision
    ) VALUES(p_company_id,p_intent_id,previous_event.aggregate_version+1,
        CASE WHEN p_to_snapshot IS NULL THEN 'run_fork_branch_execution_intent_deleted.v1'
             ELSE 'run_fork_branch_execution_intent_changed.v1' END,
        p_from_snapshot,p_to_snapshot,
        COALESCE(NULLIF(current_setting('hsm.run_fork_event_actor',true),''),session_user),
        NULLIF(current_setting('hsm.run_fork_event_reason',true),''),
        NULLIF(current_setting('hsm.run_fork_event_source_revision',true),''));
END
$$;

CREATE OR REPLACE FUNCTION public.company_run_fork_execution_intent_baseline_after_insert()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('run_fork_branch_execution_intent') THEN RETURN NULL; END IF;
    INSERT INTO public.company_run_fork_branch_execution_intent_events(
        company_id,intent_id,aggregate_version,event_type,snapshot,actor,reason,source_revision
    ) VALUES(NEW.company_id,NEW.id,1,'run_fork_branch_execution_intent_baseline.v1',to_jsonb(NEW),
        COALESCE(NULLIF(current_setting('hsm.run_fork_event_actor',true),''),session_user),
        NULLIF(current_setting('hsm.run_fork_event_reason',true),''),
        NULLIF(current_setting('hsm.run_fork_event_source_revision',true),''));
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_run_fork_execution_intent_before_update()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('run_fork_branch_execution_intent') THEN RETURN NEW; END IF;
    IF NEW.id IS DISTINCT FROM OLD.id OR NEW.company_id IS DISTINCT FROM OLD.company_id
       OR NEW.fork_id IS DISTINCT FROM OLD.fork_id OR NEW.branch_id IS DISTINCT FROM OLD.branch_id
       OR NEW.parent_run_id IS DISTINCT FROM OLD.parent_run_id OR NEW.parent_task_id IS DISTINCT FROM OLD.parent_task_id
       OR NEW.branch_task_id IS DISTINCT FROM OLD.branch_task_id OR NEW.fork_point_sequence IS DISTINCT FROM OLD.fork_point_sequence
       OR NEW.parent_event_count IS DISTINCT FROM OLD.parent_event_count OR NEW.parent_history_digest IS DISTINCT FROM OLD.parent_history_digest
       OR NEW.actor IS DISTINCT FROM OLD.actor OR NEW.created_at IS DISTINCT FROM OLD.created_at THEN
        RAISE EXCEPTION 'execution-intent identity is immutable' USING ERRCODE='check_violation';
    END IF;
    PERFORM public.company_run_fork_execution_intent_append_transition(
        OLD.company_id,OLD.id,to_jsonb(OLD),to_jsonb(NEW));
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_run_fork_execution_intent_before_delete()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('run_fork_branch_execution_intent') THEN RETURN OLD; END IF;
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id=OLD.company_id) THEN RETURN OLD; END IF;
    PERFORM public.company_run_fork_execution_intent_append_transition(OLD.company_id,OLD.id,to_jsonb(OLD),NULL);
    RETURN OLD;
END
$$;

CREATE TRIGGER company_run_fork_execution_intent_baseline_after_insert
AFTER INSERT ON public.company_os_run_fork_branch_execution_intents
FOR EACH ROW EXECUTE FUNCTION public.company_run_fork_execution_intent_baseline_after_insert();
CREATE TRIGGER company_run_fork_execution_intent_before_update
BEFORE UPDATE ON public.company_os_run_fork_branch_execution_intents
FOR EACH ROW EXECUTE FUNCTION public.company_run_fork_execution_intent_before_update();
CREATE TRIGGER company_run_fork_execution_intent_before_delete
BEFORE DELETE ON public.company_os_run_fork_branch_execution_intents
FOR EACH ROW EXECUTE FUNCTION public.company_run_fork_execution_intent_before_delete();

CREATE OR REPLACE FUNCTION public.company_replay_run_fork_branch_execution_intent(
    p_company_id UUID,p_intent_id UUID
) RETURNS TABLE(snapshot JSONB,aggregate_version BIGINT,deleted BOOLEAN)
LANGUAGE plpgsql STABLE SECURITY INVOKER SET search_path=pg_catalog,public AS $$
DECLARE event_row RECORD; expected_version BIGINT:=1; current_snapshot JSONB;
    saw_event BOOLEAN:=FALSE; saw_tombstone BOOLEAN:=FALSE;
BEGIN
    FOR event_row IN SELECT * FROM public.company_run_fork_branch_execution_intent_events
        WHERE company_id=p_company_id AND intent_id=p_intent_id ORDER BY aggregate_version LOOP
        saw_event:=TRUE;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'execution-intent event version gap: expected %, found %',expected_version,event_row.aggregate_version USING ERRCODE='check_violation';
        END IF;
        IF event_row.snapshot IS NOT NULL AND (event_row.snapshot->>'id' IS DISTINCT FROM p_intent_id::TEXT
            OR event_row.snapshot->>'company_id' IS DISTINCT FROM p_company_id::TEXT) THEN
            RAISE EXCEPTION 'execution-intent event identity does not match aggregate' USING ERRCODE='check_violation';
        END IF;
        IF expected_version=1 THEN
            IF event_row.event_type<>'run_fork_branch_execution_intent_baseline.v1' OR event_row.from_snapshot IS NOT NULL OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'execution-intent history must begin with a baseline' USING ERRCODE='check_violation';
            END IF;
            current_snapshot:=event_row.snapshot;
        ELSE
            IF saw_tombstone OR event_row.from_snapshot IS DISTINCT FROM current_snapshot THEN
                RAISE EXCEPTION 'execution-intent predecessor mismatch at version %',event_row.aggregate_version USING ERRCODE='check_violation';
            END IF;
            IF event_row.event_type='run_fork_branch_execution_intent_changed.v1' AND event_row.snapshot IS NOT NULL THEN current_snapshot:=event_row.snapshot;
            ELSIF event_row.event_type='run_fork_branch_execution_intent_deleted.v1' AND event_row.snapshot IS NULL THEN current_snapshot:=NULL; saw_tombstone:=TRUE;
            ELSE RAISE EXCEPTION 'unsupported execution-intent event shape at version %',event_row.aggregate_version USING ERRCODE='check_violation'; END IF;
        END IF;
        expected_version:=expected_version+1;
    END LOOP;
    IF NOT saw_event THEN RAISE EXCEPTION 'execution-intent history not found' USING ERRCODE='no_data_found'; END IF;
    snapshot:=current_snapshot; aggregate_version:=expected_version-1; deleted:=saw_tombstone; RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_run_fork_execution_intent_projection_drift(
    p_company_id UUID
) RETURNS TABLE(intent_id UUID,aggregate_version BIGINT,drift_kind TEXT)
LANGUAGE plpgsql STABLE SECURITY INVOKER SET search_path=pg_catalog,public AS $$
DECLARE v_id UUID; replay_row RECORD; projection_snapshot JSONB;
BEGIN
    FOR v_id IN SELECT intent.id FROM public.company_os_run_fork_branch_execution_intents intent WHERE intent.company_id=p_company_id ORDER BY intent.id LOOP
        IF NOT EXISTS (SELECT 1 FROM public.company_run_fork_branch_execution_intent_events event
            WHERE event.company_id=p_company_id AND event.intent_id=v_id) THEN
            intent_id:=v_id; aggregate_version:=NULL; drift_kind:='history_missing'; RETURN NEXT; CONTINUE;
        END IF;
        SELECT * INTO replay_row FROM public.company_replay_run_fork_branch_execution_intent(p_company_id,v_id);
        SELECT to_jsonb(intent) INTO projection_snapshot FROM public.company_os_run_fork_branch_execution_intents intent WHERE intent.company_id=p_company_id AND intent.id=v_id;
        intent_id:=v_id; aggregate_version:=replay_row.aggregate_version;
        drift_kind:=CASE WHEN replay_row.deleted AND projection_snapshot IS NULL THEN 'deleted_in_sync'
            WHEN projection_snapshot IS NULL THEN 'projection_missing'
            WHEN projection_snapshot IS DISTINCT FROM replay_row.snapshot THEN 'snapshot_mismatch'
            ELSE 'in_sync' END; RETURN NEXT;
    END LOOP;
    FOR v_id IN SELECT DISTINCT event.intent_id FROM public.company_run_fork_branch_execution_intent_events event
        WHERE event.company_id=p_company_id AND NOT EXISTS (
            SELECT 1 FROM public.company_os_run_fork_branch_execution_intents intent
             WHERE intent.company_id=event.company_id AND intent.id=event.intent_id)
        ORDER BY event.intent_id LOOP
        SELECT * INTO replay_row FROM public.company_replay_run_fork_branch_execution_intent(p_company_id,v_id);
        intent_id:=v_id; aggregate_version:=replay_row.aggregate_version;
        drift_kind:=CASE WHEN replay_row.deleted THEN 'deleted_in_sync' ELSE 'projection_missing' END; RETURN NEXT;
    END LOOP;
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_run_fork_branch_execution_intent(
    p_company_id UUID,p_intent_id UUID,p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
DECLARE existing RECORD; replay_row RECORD; restored public.company_os_run_fork_branch_execution_intents%ROWTYPE;
    source_event_id UUID; result JSONB;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_admin') OR NOT pg_has_role(session_user,'hsm_admin','MEMBER') THEN
        RAISE EXCEPTION 'execution-intent projection repair requires hsm_admin' USING ERRCODE='insufficient_privilege';
    END IF;
    SELECT * INTO existing FROM public.company_run_fork_projection_repair_receipts
     WHERE company_id=p_company_id AND aggregate_kind='run_fork_branch_execution_intent' AND aggregate_id=p_intent_id AND request_id=p_request_id;
    IF FOUND THEN RETURN jsonb_build_object('receipt_id',existing.id,'result',existing.result,'idempotent',TRUE); END IF;
    SELECT * INTO replay_row FROM public.company_replay_run_fork_branch_execution_intent(p_company_id,p_intent_id);
    IF replay_row.deleted OR replay_row.snapshot IS NULL THEN RAISE EXCEPTION 'deleted execution-intent projection cannot be recreated' USING ERRCODE='check_violation'; END IF;
    SELECT * INTO restored FROM jsonb_populate_record(NULL::public.company_os_run_fork_branch_execution_intents,replay_row.snapshot);
    PERFORM set_config('hsm.projection_rebuild_kind','run_fork_branch_execution_intent',TRUE);
    UPDATE public.company_os_run_fork_branch_execution_intents SET branch_run_id=restored.branch_run_id,
        dispatch_generation=restored.dispatch_generation,state=restored.state,failure_code=restored.failure_code,
        dispatch_started_at=restored.dispatch_started_at,bound_at=restored.bound_at,failed_at=restored.failed_at
     WHERE company_id=p_company_id AND id=p_intent_id;
    IF NOT FOUND THEN RAISE EXCEPTION 'execution-intent projection is missing and cannot be recreated safely' USING ERRCODE='check_violation'; END IF;
    SELECT id INTO source_event_id FROM public.company_run_fork_branch_execution_intent_events
     WHERE company_id=p_company_id AND intent_id=p_intent_id ORDER BY aggregate_version DESC LIMIT 1;
    result:=jsonb_build_object('repaired',TRUE,'aggregate_version',replay_row.aggregate_version,'source_event_id',source_event_id);
    INSERT INTO public.company_run_fork_projection_repair_receipts(company_id,aggregate_kind,aggregate_id,aggregate_version,source_event_id,request_id,result,created_by)
    VALUES(p_company_id,'run_fork_branch_execution_intent',p_intent_id,replay_row.aggregate_version,source_event_id,p_request_id,result,session_user);
    SELECT * INTO existing FROM public.company_run_fork_projection_repair_receipts
     WHERE company_id=p_company_id AND aggregate_kind='run_fork_branch_execution_intent' AND aggregate_id=p_intent_id AND request_id=p_request_id;
    RETURN jsonb_build_object('receipt_id',existing.id,'result',existing.result,'idempotent',FALSE);
END
$$;

ALTER TABLE public.company_run_fork_branch_execution_intent_events ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_run_fork_branch_execution_intent_events
    USING (company_id=app_current_company_id()) WITH CHECK (company_id=app_current_company_id());
REVOKE INSERT,UPDATE,DELETE ON public.company_run_fork_branch_execution_intent_events FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_admin') THEN
        GRANT SELECT ON public.company_run_fork_branch_execution_intent_events TO hsm_admin;
        GRANT EXECUTE ON FUNCTION public.company_rebuild_run_fork_branch_execution_intent(UUID,UUID,UUID) TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT ON public.company_run_fork_branch_execution_intent_events TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_replay_run_fork_branch_execution_intent(UUID,UUID),
            public.company_run_fork_execution_intent_projection_drift(UUID) TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN
        GRANT SELECT ON public.company_run_fork_branch_execution_intent_events TO hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION public.company_replay_run_fork_branch_execution_intent(UUID,UUID),
            public.company_run_fork_execution_intent_projection_drift(UUID) TO hsm_company_readonly;
    END IF;
END
$$;

COMMENT ON TABLE public.company_run_fork_branch_execution_intent_events IS
    'Append-only complete dispatch-intent snapshots; the intent row is a recoverable runtime projection.';
