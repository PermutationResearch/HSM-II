-- The active model is a mutable hot choice, not an immutable ledger row.
-- Keep that row as a disposable projection and append complete adoption
-- snapshots for replay, drift detection, repair, and external anchoring.

INSERT INTO public.company_event_schema_registry(
    aggregate_kind,event_type,schema_version,decoder_ref,compatibility_mode,
    predecessor_schema_version,upcaster_ref,migration_ref
)
VALUES
    ('active_model','active_model_baseline.v1',1,'company_replay_active_model','baseline',NULL,NULL,'migration:20260809176000'),
    ('active_model','active_model_changed.v1',1,'company_replay_active_model','baseline',NULL,NULL,'migration:20260809176000'),
    ('active_model','active_model_deleted.v1',1,'company_replay_active_model','baseline',NULL,NULL,'migration:20260809176000')
ON CONFLICT (aggregate_kind,event_type,schema_version) DO NOTHING;

CREATE TABLE public.company_active_model_events (
    id                UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    company_id        UUID NOT NULL REFERENCES public.companies(id) ON DELETE CASCADE,
    aggregate_id      UUID NOT NULL,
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
    CONSTRAINT company_active_model_events_type_chk CHECK (
        event_type IN ('active_model_baseline.v1','active_model_changed.v1','active_model_deleted.v1')
    ),
    CONSTRAINT company_active_model_events_shape_chk CHECK (
        (event_type='active_model_baseline.v1' AND aggregate_version=1
            AND from_snapshot IS NULL AND snapshot IS NOT NULL)
        OR
        (event_type='active_model_changed.v1' AND aggregate_version>1
            AND from_snapshot IS NOT NULL AND snapshot IS NOT NULL
            AND from_snapshot IS DISTINCT FROM snapshot)
        OR
        (event_type='active_model_deleted.v1' AND aggregate_version>1
            AND from_snapshot IS NOT NULL AND snapshot IS NULL)
    ),
    CONSTRAINT company_active_model_events_snapshot_chk CHECK (
        (from_snapshot IS NULL OR jsonb_typeof(from_snapshot)='object')
        AND (snapshot IS NULL OR (jsonb_typeof(snapshot)='object'
            AND snapshot ? 'company_id'
            AND snapshot->>'company_id'=aggregate_id::TEXT))
    ),
    CONSTRAINT company_active_model_events_idempotency_chk CHECK (
        idempotency_key IS NULL OR char_length(btrim(idempotency_key)) BETWEEN 1 AND 512
    ),
    CONSTRAINT company_active_model_events_version_uq
        UNIQUE (company_id, aggregate_id, aggregate_version)
);
CREATE INDEX company_active_model_events_replay_idx
    ON public.company_active_model_events(company_id,aggregate_id,aggregate_version);
CREATE UNIQUE INDEX company_active_model_events_idempotency_uq
    ON public.company_active_model_events(company_id,idempotency_key)
    WHERE idempotency_key IS NOT NULL;

INSERT INTO public.company_active_model_events(
    company_id,aggregate_id,aggregate_version,event_type,snapshot,actor,reason,source_revision
)
SELECT model.company_id,model.company_id,1,'active_model_baseline.v1',to_jsonb(model),
       'migration:20260809176000','migration boundary baseline','20260809176000'
  FROM public.company_active_model model
 ORDER BY model.company_id;

CREATE OR REPLACE FUNCTION public.company_active_model_event_provenance_before_insert()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
DECLARE raw_causation TEXT:=NULLIF(current_setting('hsm.event_causation_id',true),'');
    raw_correlation TEXT:=NULLIF(current_setting('hsm.event_correlation_id',true),'');
    raw_idempotency TEXT:=NULLIF(btrim(current_setting('hsm.event_idempotency_key',true)),'');
BEGIN
    IF NEW.causation_id IS NULL AND raw_causation IS NOT NULL THEN NEW.causation_id:=raw_causation::UUID; END IF;
    IF NEW.correlation_id IS NULL AND raw_correlation IS NOT NULL THEN NEW.correlation_id:=raw_correlation::UUID; END IF;
    IF NEW.idempotency_key IS NULL AND raw_idempotency IS NOT NULL THEN NEW.idempotency_key:=raw_idempotency;
    ELSIF NEW.idempotency_key IS NOT NULL THEN NEW.idempotency_key:=btrim(NEW.idempotency_key); END IF;
    IF NOT EXISTS (SELECT 1 FROM public.company_event_schema_registry schema
        WHERE schema.aggregate_kind='active_model' AND schema.event_type=NEW.event_type
          AND schema.schema_version=NEW.schema_version) THEN
        RAISE EXCEPTION 'unsupported immutable active-model event schema: %, %',NEW.event_type,NEW.schema_version USING ERRCODE='check_violation';
    END IF;
    RETURN NEW;
END
$$;
CREATE TRIGGER company_active_model_events_provenance_before_insert
BEFORE INSERT ON public.company_active_model_events
FOR EACH ROW EXECUTE FUNCTION public.company_active_model_event_provenance_before_insert();

CREATE OR REPLACE FUNCTION public.company_active_model_events_forbid_mutation()
RETURNS trigger LANGUAGE plpgsql SECURITY INVOKER SET search_path=pg_catalog,public AS $$
BEGIN
    IF TG_OP='DELETE' AND NOT EXISTS (SELECT 1 FROM public.companies WHERE id=OLD.company_id) THEN RETURN OLD; END IF;
    RAISE EXCEPTION 'company_active_model_events are append-only' USING ERRCODE='check_violation';
END
$$;
CREATE TRIGGER company_active_model_events_append_only
BEFORE UPDATE OR DELETE ON public.company_active_model_events
FOR EACH ROW EXECUTE FUNCTION public.company_active_model_events_forbid_mutation();

CREATE OR REPLACE FUNCTION public.company_active_model_append_transition(
    p_company_id UUID,p_from_snapshot JSONB,p_to_snapshot JSONB
) RETURNS VOID LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
DECLARE previous_event RECORD;
BEGIN
    IF public.company_projection_rebuild_authorized('active_model') THEN RETURN; END IF;
    IF p_to_snapshot IS NOT DISTINCT FROM p_from_snapshot THEN RETURN; END IF;
    SELECT event.aggregate_version,event.snapshot,event.event_type INTO previous_event
      FROM public.company_active_model_events event
     WHERE event.company_id=p_company_id AND event.aggregate_id=p_company_id
     ORDER BY event.aggregate_version DESC LIMIT 1 FOR UPDATE;
    IF NOT FOUND OR previous_event.event_type='active_model_deleted.v1'
       OR previous_event.snapshot IS DISTINCT FROM p_from_snapshot THEN
        RAISE EXCEPTION 'active-model projection drifted before transition' USING ERRCODE='check_violation';
    END IF;
    INSERT INTO public.company_active_model_events(
        company_id,aggregate_id,aggregate_version,event_type,from_snapshot,snapshot,actor,reason,source_revision
    ) VALUES(p_company_id,p_company_id,previous_event.aggregate_version+1,
        CASE WHEN p_to_snapshot IS NULL THEN 'active_model_deleted.v1' ELSE 'active_model_changed.v1' END,
        p_from_snapshot,p_to_snapshot,
        COALESCE(NULLIF(current_setting('hsm.active_model_event_actor',true),''),session_user),
        NULLIF(current_setting('hsm.active_model_event_reason',true),''),
        NULLIF(current_setting('hsm.active_model_event_source_revision',true),''));
END
$$;

CREATE OR REPLACE FUNCTION public.company_active_model_baseline_after_insert()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('active_model') THEN RETURN NULL; END IF;
    INSERT INTO public.company_active_model_events(
        company_id,aggregate_id,aggregate_version,event_type,snapshot,actor,reason,source_revision
    ) VALUES(NEW.company_id,NEW.company_id,1,'active_model_baseline.v1',to_jsonb(NEW),
        COALESCE(NULLIF(current_setting('hsm.active_model_event_actor',true),''),session_user),
        NULLIF(current_setting('hsm.active_model_event_reason',true),''),
        NULLIF(current_setting('hsm.active_model_event_source_revision',true),''));
    RETURN NULL;
END
$$;

CREATE OR REPLACE FUNCTION public.company_active_model_before_update()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('active_model') THEN RETURN NEW; END IF;
    IF NEW.company_id IS DISTINCT FROM OLD.company_id THEN
        RAISE EXCEPTION 'active-model company identity is immutable' USING ERRCODE='check_violation';
    END IF;
    PERFORM public.company_active_model_append_transition(OLD.company_id,to_jsonb(OLD),to_jsonb(NEW));
    RETURN NEW;
END
$$;

CREATE OR REPLACE FUNCTION public.company_active_model_before_delete()
RETURNS trigger LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
BEGIN
    IF public.company_projection_rebuild_authorized('active_model') THEN RETURN OLD; END IF;
    IF NOT EXISTS (SELECT 1 FROM public.companies WHERE id=OLD.company_id) THEN RETURN OLD; END IF;
    PERFORM public.company_active_model_append_transition(OLD.company_id,to_jsonb(OLD),NULL);
    RETURN OLD;
END
$$;

CREATE TRIGGER company_active_model_baseline_after_insert AFTER INSERT ON public.company_active_model
FOR EACH ROW EXECUTE FUNCTION public.company_active_model_baseline_after_insert();
CREATE TRIGGER company_active_model_before_update BEFORE UPDATE ON public.company_active_model
FOR EACH ROW EXECUTE FUNCTION public.company_active_model_before_update();
CREATE TRIGGER company_active_model_before_delete BEFORE DELETE ON public.company_active_model
FOR EACH ROW EXECUTE FUNCTION public.company_active_model_before_delete();

CREATE OR REPLACE FUNCTION public.company_replay_active_model(
    p_company_id UUID
) RETURNS TABLE(snapshot JSONB,aggregate_version BIGINT,deleted BOOLEAN)
LANGUAGE plpgsql STABLE SECURITY INVOKER SET search_path=pg_catalog,public AS $$
DECLARE event_row RECORD; expected_version BIGINT:=1; current_snapshot JSONB;
    saw_event BOOLEAN:=FALSE; saw_tombstone BOOLEAN:=FALSE;
BEGIN
    FOR event_row IN SELECT * FROM public.company_active_model_events
        WHERE company_id=p_company_id AND aggregate_id=p_company_id ORDER BY aggregate_version LOOP
        saw_event:=TRUE;
        IF event_row.aggregate_version IS DISTINCT FROM expected_version THEN
            RAISE EXCEPTION 'active-model event version gap: expected %, found %',expected_version,event_row.aggregate_version USING ERRCODE='check_violation';
        END IF;
        IF event_row.snapshot IS NOT NULL AND event_row.snapshot->>'company_id' IS DISTINCT FROM p_company_id::TEXT THEN
            RAISE EXCEPTION 'active-model event identity does not match aggregate' USING ERRCODE='check_violation';
        END IF;
        IF expected_version=1 THEN
            IF event_row.event_type<>'active_model_baseline.v1' OR event_row.from_snapshot IS NOT NULL OR event_row.snapshot IS NULL THEN
                RAISE EXCEPTION 'active-model history must begin with a baseline' USING ERRCODE='check_violation';
            END IF;
            current_snapshot:=event_row.snapshot;
        ELSE
            IF saw_tombstone OR event_row.from_snapshot IS DISTINCT FROM current_snapshot THEN
                RAISE EXCEPTION 'active-model predecessor mismatch at version %',event_row.aggregate_version USING ERRCODE='check_violation';
            END IF;
            IF event_row.event_type='active_model_changed.v1' AND event_row.snapshot IS NOT NULL THEN current_snapshot:=event_row.snapshot;
            ELSIF event_row.event_type='active_model_deleted.v1' AND event_row.snapshot IS NULL THEN current_snapshot:=NULL; saw_tombstone:=TRUE;
            ELSE RAISE EXCEPTION 'unsupported active-model event shape at version %',event_row.aggregate_version USING ERRCODE='check_violation'; END IF;
        END IF;
        expected_version:=expected_version+1;
    END LOOP;
    IF NOT saw_event THEN RAISE EXCEPTION 'active-model history not found' USING ERRCODE='no_data_found'; END IF;
    snapshot:=current_snapshot; aggregate_version:=expected_version-1; deleted:=saw_tombstone; RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_active_model_projection_drift(
    p_company_id UUID
) RETURNS TABLE(aggregate_version BIGINT,drift_kind TEXT)
LANGUAGE plpgsql STABLE SECURITY INVOKER SET search_path=pg_catalog,public AS $$
DECLARE replay_row RECORD; projection_snapshot JSONB;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM public.company_active_model_events event
        WHERE event.company_id=p_company_id AND event.aggregate_id=p_company_id) THEN
        aggregate_version:=NULL;
        drift_kind:='history_missing';
        RETURN NEXT;
        RETURN;
    END IF;
    SELECT * INTO replay_row FROM public.company_replay_active_model(p_company_id);
    IF NOT FOUND THEN
        aggregate_version:=NULL;
        drift_kind:='history_missing';
        RETURN NEXT;
        RETURN;
    END IF;
    SELECT to_jsonb(model) INTO projection_snapshot FROM public.company_active_model model WHERE model.company_id=p_company_id;
    aggregate_version:=replay_row.aggregate_version;
    drift_kind:=CASE WHEN replay_row.deleted AND projection_snapshot IS NULL THEN 'deleted_in_sync'
        WHEN projection_snapshot IS NULL THEN 'projection_missing'
        WHEN projection_snapshot IS DISTINCT FROM replay_row.snapshot THEN 'snapshot_mismatch'
        ELSE 'in_sync' END;
    RETURN NEXT;
END
$$;

CREATE OR REPLACE FUNCTION public.company_rebuild_active_model(
    p_company_id UUID,p_request_id UUID
) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public AS $$
DECLARE existing RECORD; replay_row RECORD; restored public.company_active_model%ROWTYPE; source_event_id UUID; result JSONB;
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_admin') OR NOT pg_has_role(session_user,'hsm_admin','MEMBER') THEN
        RAISE EXCEPTION 'active-model projection repair requires hsm_admin' USING ERRCODE='insufficient_privilege';
    END IF;
    SELECT * INTO existing FROM public.company_run_fork_projection_repair_receipts
     WHERE company_id=p_company_id AND aggregate_kind='active_model' AND aggregate_id=p_company_id AND request_id=p_request_id;
    IF FOUND THEN RETURN jsonb_build_object('receipt_id',existing.id,'result',existing.result,'idempotent',TRUE); END IF;
    SELECT * INTO replay_row FROM public.company_replay_active_model(p_company_id);
    IF replay_row.deleted OR replay_row.snapshot IS NULL THEN RAISE EXCEPTION 'deleted active-model projection cannot be recreated' USING ERRCODE='check_violation'; END IF;
    SELECT * INTO restored FROM jsonb_populate_record(NULL::public.company_active_model,replay_row.snapshot);
    PERFORM set_config('hsm.projection_rebuild_kind','active_model',TRUE);
    UPDATE public.company_active_model SET model_id=restored.model_id,adopted_by=restored.adopted_by,
        adopted_at=restored.adopted_at,parity_verdict_id=restored.parity_verdict_id,forced=restored.forced
     WHERE company_id=p_company_id;
    IF NOT FOUND THEN RAISE EXCEPTION 'active-model projection is missing and cannot be recreated safely' USING ERRCODE='check_violation'; END IF;
    SELECT id INTO source_event_id FROM public.company_active_model_events
     WHERE company_id=p_company_id AND aggregate_id=p_company_id ORDER BY aggregate_version DESC LIMIT 1;
    result:=jsonb_build_object('repaired',TRUE,'aggregate_version',replay_row.aggregate_version,'source_event_id',source_event_id);
    INSERT INTO public.company_run_fork_projection_repair_receipts(company_id,aggregate_kind,aggregate_id,aggregate_version,source_event_id,request_id,result,created_by)
    VALUES(p_company_id,'active_model',p_company_id,replay_row.aggregate_version,source_event_id,p_request_id,result,session_user);
    SELECT * INTO existing FROM public.company_run_fork_projection_repair_receipts
     WHERE company_id=p_company_id AND aggregate_kind='active_model' AND aggregate_id=p_company_id AND request_id=p_request_id;
    RETURN jsonb_build_object('receipt_id',existing.id,'result',existing.result,'idempotent',FALSE);
END
$$;

ALTER TABLE public.company_active_model_events ENABLE ROW LEVEL SECURITY;
CREATE POLICY company_isolation ON public.company_active_model_events
    USING (company_id=app_current_company_id()) WITH CHECK (company_id=app_current_company_id());
REVOKE INSERT,UPDATE,DELETE ON public.company_active_model_events FROM PUBLIC;

DO $$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_admin') THEN
        GRANT SELECT ON public.company_active_model_events TO hsm_admin;
        GRANT EXECUTE ON FUNCTION public.company_rebuild_active_model(UUID,UUID) TO hsm_admin;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_runtime') THEN
        GRANT SELECT ON public.company_active_model_events TO hsm_company_runtime;
        GRANT EXECUTE ON FUNCTION public.company_replay_active_model(UUID), public.company_active_model_projection_drift(UUID) TO hsm_company_runtime;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='hsm_company_readonly') THEN
        GRANT SELECT ON public.company_active_model_events TO hsm_company_readonly;
        GRANT EXECUTE ON FUNCTION public.company_replay_active_model(UUID), public.company_active_model_projection_drift(UUID) TO hsm_company_readonly;
    END IF;
END
$$;

COMMENT ON TABLE public.company_active_model_events IS
    'Append-only complete adopted-model snapshots; company_active_model is the replayable hot projection.';
