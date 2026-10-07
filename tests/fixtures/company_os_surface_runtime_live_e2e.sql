\set ON_ERROR_STOP on

BEGIN;

INSERT INTO companies(id,slug,display_name)
VALUES ('20000000-0000-0000-0000-000000000001','surface-live-e2e','Surface Live E2E');

INSERT INTO companies(id,slug,display_name)
VALUES ('10000000-0000-0000-0000-000000000001','surface-live-e2e-second','Surface Live E2E Second Tenant');

INSERT INTO tasks(id,company_id,title,display_number)
VALUES (
  '20000000-0000-0000-0000-000000000002',
  '20000000-0000-0000-0000-000000000001',
  'Surface fixture task',
  1
);

INSERT INTO tasks(id,company_id,title,display_number)
VALUES (
  '10000000-0000-0000-0000-000000000002',
  '10000000-0000-0000-0000-000000000001',
  'Second tenant surface fixture task',
  1
);

INSERT INTO agent_runs(id,company_id,task_id,status,external_system,meta)
VALUES (
  '20000000-0000-0000-0000-000000000003',
  '20000000-0000-0000-0000-000000000001',
  '20000000-0000-0000-0000-000000000002',
  'running',
  'operator-chat',
  '{"thread_id":"20000000-0000-0000-0000-000000000004","task_lifecycle_authority":"none"}'::jsonb
);

INSERT INTO agent_runs(id,company_id,task_id,status,external_system,meta)
VALUES (
  '10000000-0000-0000-0000-000000000011',
  '10000000-0000-0000-0000-000000000001',
  '10000000-0000-0000-0000-000000000002',
  'running',
  'operator-chat',
  '{"task_lifecycle_authority":"none"}'::jsonb
);

INSERT INTO company_surface_documents(
  id,company_id,run_id,task_id,owner,provenance_kind,source_id,
  content,content_sha256
) VALUES (
  '20000000-0000-0000-0000-000000000005',
  '20000000-0000-0000-0000-000000000001',
  '20000000-0000-0000-0000-000000000003',
  '20000000-0000-0000-0000-000000000002',
  'surface-agent-proof',
  'agent',
  'surface-agent-proof',
  '{
    "schema":"hsm.company_os.surface.v0",
    "kind":"run_review",
    "title":"Surface durability proof",
    "runId":"20000000-0000-0000-0000-000000000003",
    "taskId":"20000000-0000-0000-0000-000000000002",
    "tree":{"type":"stack","key":"root","children":[
      {"type":"text","key":"summary","text":"Persisted fixture surface."}
    ]}
  }'::jsonb,
  repeat('a',64)
);

INSERT INTO company_surface_documents(
  id,company_id,run_id,task_id,owner,provenance_kind,source_id,
  content,content_sha256
) VALUES (
  '10000000-0000-0000-0000-000000000015',
  '10000000-0000-0000-0000-000000000001',
  '10000000-0000-0000-0000-000000000011',
  '10000000-0000-0000-0000-000000000002',
  'surface-agent-proof',
  'agent',
  'surface-agent-proof',
  '{
    "schema":"hsm.company_os.surface.v0",
    "kind":"run_review",
    "title":"Gateway company surface",
    "runId":"10000000-0000-0000-0000-000000000011",
    "taskId":"10000000-0000-0000-0000-000000000002",
    "tree":{"type":"stack","key":"root","children":[
      {"type":"text","key":"summary","text":"Second tenant fixture surface."}
    ]}
  }'::jsonb,
  repeat('b',64)
);

INSERT INTO company_surface_events(
  company_id,surface_id,revision,event_type,actor,idempotency_key,
  request_sha256,content
)
SELECT d.company_id,d.id,d.revision,'published',d.owner,'surface-a-publish',
       repeat('c',64),
       jsonb_build_object(
         'id',d.id,'companyId',d.company_id,'owner',d.owner,'revision',d.revision,
         'lifecycle',d.lifecycle,
         'provenance',jsonb_build_object('kind',d.provenance_kind,'sourceId',d.source_id),
         'createdAt',d.created_at,'updatedAt',d.updated_at,'content',d.content
       )
  FROM company_surface_documents d
 WHERE d.id='20000000-0000-0000-0000-000000000005'
RETURNING cursor AS surface_a_publish_cursor \gset

INSERT INTO company_surface_idempotency(
  company_id,actor,idempotency_key,surface_id,cursor,event_type,
  request_sha256,response_document
)
SELECT d.company_id,d.owner,'surface-a-publish',d.id,:'surface_a_publish_cursor'::bigint,
       'published',repeat('c',64),
       jsonb_build_object(
         'id',d.id,'companyId',d.company_id,'owner',d.owner,'revision',d.revision,
         'lifecycle',d.lifecycle,
         'provenance',jsonb_build_object('kind',d.provenance_kind,'sourceId',d.source_id),
         'createdAt',d.created_at,'updatedAt',d.updated_at,'content',d.content
       )
  FROM company_surface_documents d
 WHERE d.id='20000000-0000-0000-0000-000000000005';

INSERT INTO company_surface_events(
  company_id,surface_id,revision,event_type,actor,idempotency_key,
  request_sha256,content
)
SELECT d.company_id,d.id,d.revision,'published',d.owner,'surface-b-publish',
       repeat('d',64),
       jsonb_build_object(
         'id',d.id,'companyId',d.company_id,'owner',d.owner,'revision',d.revision,
         'lifecycle',d.lifecycle,
         'provenance',jsonb_build_object('kind',d.provenance_kind,'sourceId',d.source_id),
         'createdAt',d.created_at,'updatedAt',d.updated_at,'content',d.content
       )
  FROM company_surface_documents d
 WHERE d.id='10000000-0000-0000-0000-000000000015'
RETURNING cursor AS surface_b_publish_cursor \gset

INSERT INTO company_surface_idempotency(
  company_id,actor,idempotency_key,surface_id,cursor,event_type,
  request_sha256,response_document
)
SELECT d.company_id,d.owner,'surface-b-publish',d.id,:'surface_b_publish_cursor'::bigint,
       'published',repeat('d',64),
       jsonb_build_object(
         'id',d.id,'companyId',d.company_id,'owner',d.owner,'revision',d.revision,
         'lifecycle',d.lifecycle,
         'provenance',jsonb_build_object('kind',d.provenance_kind,'sourceId',d.source_id),
         'createdAt',d.created_at,'updatedAt',d.updated_at,'content',d.content
       )
  FROM company_surface_documents d
 WHERE d.id='10000000-0000-0000-0000-000000000015';

UPDATE company_surface_documents
   SET revision=2,updated_at=clock_timestamp()
 WHERE id='20000000-0000-0000-0000-000000000005';

INSERT INTO company_surface_events(
  company_id,surface_id,revision,event_type,actor,idempotency_key,
  request_sha256,content,input
)
SELECT d.company_id,d.id,d.revision,'surface.action','surface-human-proof',
       'surface-a-action',repeat('e',64),
       jsonb_build_object(
         'id',d.id,'companyId',d.company_id,'owner',d.owner,'revision',d.revision,
         'lifecycle',d.lifecycle,
         'provenance',jsonb_build_object('kind',d.provenance_kind,'sourceId',d.source_id),
         'createdAt',d.created_at,'updatedAt',d.updated_at,'content',d.content
       ),
       '{"revision":2,"nodeKey":"summary"}'::jsonb
  FROM company_surface_documents d
 WHERE d.id='20000000-0000-0000-0000-000000000005'
RETURNING cursor AS surface_a_action_cursor \gset

INSERT INTO company_surface_idempotency(
  company_id,actor,idempotency_key,surface_id,cursor,event_type,
  request_sha256,response
)
VALUES (
  '20000000-0000-0000-0000-000000000001','surface-human-proof','surface-a-action',
  '20000000-0000-0000-0000-000000000005',:'surface_a_action_cursor'::bigint,
  'surface.action',repeat('e',64),
  jsonb_build_object(
    'cursor',:'surface_a_action_cursor'::bigint,
    'surfaceId','20000000-0000-0000-0000-000000000005',
    'revision',2,'eventType','surface.action','replayed',false
  )
);

COMMIT;

DO $append_only$
BEGIN
  UPDATE company_surface_events SET content='{}'::jsonb
   WHERE company_id='10000000-0000-0000-0000-000000000001'
     AND idempotency_key='surface-b-publish';
  RAISE EXCEPTION 'Surface event update unexpectedly succeeded';
EXCEPTION WHEN check_violation THEN
  NULL;
END
$append_only$;

SET ROLE hsm_company_runtime;
BEGIN;
SELECT public.company_set_tenant_context('20000000-0000-0000-0000-000000000001');

DO $tenant_scope$
DECLARE
  visible_a BIGINT;
  visible_b BIGINT;
BEGIN
  SELECT count(*) INTO visible_a FROM company_surface_documents
   WHERE company_id='20000000-0000-0000-0000-000000000001';
  SELECT count(*) INTO visible_b FROM company_surface_documents
   WHERE company_id='10000000-0000-0000-0000-000000000001';
  IF visible_a <> 1 OR visible_b <> 0 THEN
    RAISE EXCEPTION 'Surface tenant isolation failed: company A %, company B %', visible_a, visible_b;
  END IF;

  BEGIN
    INSERT INTO company_surface_events(
      company_id,surface_id,revision,event_type,actor,idempotency_key,
      request_sha256,content
    )
    VALUES (
      '10000000-0000-0000-0000-000000000001',
      '10000000-0000-0000-0000-000000000015',
      2,
      'surface.action',
      'cross-tenant-proof',
      'cross-tenant-surface-write',
      repeat('f',64),
      '{"content":{"schema":"hsm.company_os.surface.v0"}}'::jsonb
    );
    RAISE EXCEPTION 'Cross-company Surface event write unexpectedly succeeded';
  EXCEPTION WHEN insufficient_privilege THEN
    NULL;
  END;
END
$tenant_scope$;

SELECT public.company_surface_compact_events(
  '20000000-0000-0000-0000-000000000001',
  (SELECT max(cursor) FROM company_surface_events
    WHERE company_id='20000000-0000-0000-0000-000000000001')
);

DO $recovery$
DECLARE
  event_count BIGINT;
  snapshot_count BIGINT;
  saved_revision BIGINT;
  saved_actor TEXT;
  replay_count BIGINT;
  watermark BIGINT;
BEGIN
  SELECT count(*) INTO event_count FROM company_surface_events
   WHERE company_id='20000000-0000-0000-0000-000000000001';
  SELECT count(*),max(revision),max(actor)
    INTO snapshot_count,saved_revision,saved_actor
    FROM company_surface_snapshots
   WHERE company_id='20000000-0000-0000-0000-000000000001';
  SELECT count(*) INTO replay_count FROM company_surface_idempotency
   WHERE company_id='20000000-0000-0000-0000-000000000001';
  SELECT compacted_through_cursor INTO watermark FROM company_surface_event_compaction_state
   WHERE company_id='20000000-0000-0000-0000-000000000001';

  IF event_count <> 0 OR snapshot_count <> 1 OR saved_revision <> 2
     OR saved_actor <> 'surface-human-proof' OR replay_count <> 2
     OR watermark IS NULL OR watermark < 1 THEN
    RAISE EXCEPTION 'Surface compaction recovery failed: events %, snapshots %, revision %, actor %, replays %, watermark %',
      event_count,snapshot_count,saved_revision,saved_actor,replay_count,watermark;
  END IF;
END
$recovery$;

COMMIT;
RESET ROLE;

DO $other_tenant_retained$
BEGIN
  IF (SELECT count(*) FROM company_surface_events
       WHERE company_id='10000000-0000-0000-0000-000000000001') <> 1 THEN
    RAISE EXCEPTION 'Compaction crossed the tenant boundary';
  END IF;
  IF (SELECT count(*) FROM company_surface_idempotency
       WHERE company_id='20000000-0000-0000-0000-000000000001') <> 2 THEN
    RAISE EXCEPTION 'Compaction discarded idempotency replay results';
  END IF;
END
$other_tenant_retained$;

SELECT json_build_object(
  'fixture','company_surface_runtime_live_e2e',
  'tenantIsolation','passed',
  'appendOnlyEvents','passed',
  'snapshotRevision',2,
  'compactionIdempotencyRows',2,
  'otherTenantEvents',1
);
