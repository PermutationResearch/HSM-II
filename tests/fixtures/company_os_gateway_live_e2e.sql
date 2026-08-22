\set ON_ERROR_STOP on

BEGIN;

INSERT INTO companies(id,slug,display_name)
VALUES ('10000000-0000-0000-0000-000000000001','gateway-live-e2e','Gateway Live E2E');

INSERT INTO tasks(id,company_id,title,display_number)
VALUES (
  '10000000-0000-0000-0000-000000000002',
  '10000000-0000-0000-0000-000000000001',
  'Gateway fixture task',
  1
);

INSERT INTO company_connectors(
  id,company_id,connector_key,label,provider_key,policy,status
) VALUES (
  '10000000-0000-0000-0000-000000000003',
  '10000000-0000-0000-0000-000000000001',
  'slack-gateway','Slack Gateway','slack',
  '{"inbound_enabled":true,"outbound_enabled":true}'::jsonb,
  'configured'
);

INSERT INTO company_gateway_threads(
  id,company_id,platform,external_workspace_id,external_thread_id,task_id
) VALUES (
  '10000000-0000-0000-0000-000000000004',
  '10000000-0000-0000-0000-000000000001',
  'slack','T-live','C-live:1.0',
  '10000000-0000-0000-0000-000000000002'
);

INSERT INTO company_gateway_events(
  id,company_id,thread_id,task_id,direction,event_type,platform,
  external_message_id,idempotency_key,actor,payload,policy_decision,receipt_id
) VALUES (
  '10000000-0000-0000-0000-000000000005',
  '10000000-0000-0000-0000-000000000001',
  '10000000-0000-0000-0000-000000000004',
  '10000000-0000-0000-0000-000000000002',
  'inbound','message_received','slack','Ev-live','sha256:inbound-live',
  'gateway-live-worker',
  '{"text":"signed fixture","schema":"hsm.company_os.gateway.v1"}'::jsonb,
  '{"decision":"admitted","signature":"fixture_verified"}'::jsonb,
  '10000000-0000-0000-0000-000000000006'
);

INSERT INTO governance_events(
  id,company_id,actor,action,subject_type,subject_id,payload,severity,origin
) VALUES (
  '10000000-0000-0000-0000-000000000006',
  '10000000-0000-0000-0000-000000000001',
  'gateway-live-worker','gateway_inbound_received','gateway_event',
  '10000000-0000-0000-0000-000000000005','{"fixture":true}'::jsonb,'info','system'
);

INSERT INTO company_gateway_outbox(
  id,company_id,thread_id,task_id,connector_id,platform,
  external_workspace_id,external_thread_id,body,idempotency_key,status
) VALUES (
  '10000000-0000-0000-0000-000000000007',
  '10000000-0000-0000-0000-000000000001',
  '10000000-0000-0000-0000-000000000004',
  '10000000-0000-0000-0000-000000000002',
  '10000000-0000-0000-0000-000000000003',
  'slack','T-live','C-live:1.0','governed reply','sha256:outbound-live','queued'
);

UPDATE company_gateway_outbox
SET status='claimed', claimed_by='transport-live-worker',
    claim_token='10000000-0000-0000-0000-000000000008', claimed_at=NOW(),
    claim_expires_at=NOW()+interval '5 minutes', attempt_count=attempt_count+1
WHERE id='10000000-0000-0000-0000-000000000007' AND status='queued';

INSERT INTO company_gateway_events(
  id,company_id,thread_id,task_id,direction,event_type,platform,
  idempotency_key,actor,payload,policy_decision,receipt_id
) VALUES (
  '10000000-0000-0000-0000-000000000009',
  '10000000-0000-0000-0000-000000000001',
  '10000000-0000-0000-0000-000000000004',
  '10000000-0000-0000-0000-000000000002',
  'outbound','claimed','slack','outbound:sha256:outbound-live:claimed',
  'transport-live-worker','{"claim":"accepted"}'::jsonb,
  '{"decision":"admitted"}'::jsonb,
  '10000000-0000-0000-0000-000000000010'
);

INSERT INTO governance_events(
  id,company_id,actor,action,subject_type,subject_id,payload,severity,origin
) VALUES (
  '10000000-0000-0000-0000-000000000010',
  '10000000-0000-0000-0000-000000000001',
  'transport-live-worker','gateway_outbound_claimed','gateway_outbox',
  '10000000-0000-0000-0000-000000000007','{"fixture":true}'::jsonb,'info','system'
);

INSERT INTO company_gateway_outbox(
  id,company_id,thread_id,task_id,connector_id,platform,
  external_workspace_id,external_thread_id,body,idempotency_key,status
) VALUES (
  '10000000-0000-0000-0000-000000000013',
  '10000000-0000-0000-0000-000000000001',
  '10000000-0000-0000-0000-000000000004',
  '10000000-0000-0000-0000-000000000002',
  '10000000-0000-0000-0000-000000000003',
  'slack','T-live','C-live:1.0','retry reply','sha256:retry-live','queued'
);
UPDATE company_gateway_outbox
SET status='claimed',claimed_by='transport-live-worker',
    claim_token='10000000-0000-0000-0000-000000000014',claimed_at=NOW(),
    claim_expires_at=NOW()+interval '5 minutes',attempt_count=attempt_count+1
WHERE id='10000000-0000-0000-0000-000000000013';
UPDATE company_gateway_outbox
SET status='queued',claimed_by=NULL,claim_token=NULL,claimed_at=NULL,
    claim_expires_at=NULL,next_attempt_at=NOW()+interval '5 seconds',
    last_error='transient fixture'
WHERE id='10000000-0000-0000-0000-000000000013';

UPDATE company_gateway_outbox
SET status='delivered', external_message_id='2.0', delivered_at=NOW()
WHERE id='10000000-0000-0000-0000-000000000007'
  AND status='claimed'
  AND claim_token='10000000-0000-0000-0000-000000000008';

INSERT INTO company_gateway_events(
  id,company_id,thread_id,task_id,direction,event_type,platform,
  external_message_id,idempotency_key,actor,payload,policy_decision,receipt_id
) VALUES (
  '10000000-0000-0000-0000-000000000011',
  '10000000-0000-0000-0000-000000000001',
  '10000000-0000-0000-0000-000000000004',
  '10000000-0000-0000-0000-000000000002',
  'outbound','delivered','slack','2.0','outbound:sha256:outbound-live:delivered',
  'transport-live-worker','{"transcript":{"platform":"slack"}}'::jsonb,
  '{"decision":"admitted"}'::jsonb,
  '10000000-0000-0000-0000-000000000012'
);

INSERT INTO governance_events(
  id,company_id,actor,action,subject_type,subject_id,payload,severity,origin
) VALUES (
  '10000000-0000-0000-0000-000000000012',
  '10000000-0000-0000-0000-000000000001',
  'transport-live-worker','gateway_outbound_delivered','gateway_outbox',
  '10000000-0000-0000-0000-000000000007','{"fixture":true}'::jsonb,'info','system'
);

DO $proof$
DECLARE
  outbox_status text;
  gateway_events bigint;
  gateway_receipts bigint;
BEGIN
  SELECT status INTO STRICT outbox_status
  FROM company_gateway_outbox
  WHERE id='10000000-0000-0000-0000-000000000007';
  IF outbox_status <> 'delivered' THEN
    RAISE EXCEPTION 'expected delivered outbox, got %', outbox_status;
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM company_gateway_outbox
    WHERE id='10000000-0000-0000-0000-000000000013'
      AND status='queued' AND attempt_count=1
      AND claim_token IS NULL AND claim_expires_at IS NULL
      AND next_attempt_at > created_at
  ) THEN
    RAISE EXCEPTION 'transient retry did not return to a leased queued state';
  END IF;

  SELECT COUNT(*) INTO gateway_events
  FROM company_gateway_events
  WHERE company_id='10000000-0000-0000-0000-000000000001';
  IF gateway_events <> 3 THEN
    RAISE EXCEPTION 'expected 3 gateway events, got %', gateway_events;
  END IF;

  SELECT COUNT(*) INTO gateway_receipts
  FROM governance_events
  WHERE company_id='10000000-0000-0000-0000-000000000001'
    AND action LIKE 'gateway_%';
  IF gateway_receipts <> 3 THEN
    RAISE EXCEPTION 'expected 3 gateway receipts, got %', gateway_receipts;
  END IF;

  BEGIN
    UPDATE company_gateway_events
    SET payload='{}'::jsonb
    WHERE id='10000000-0000-0000-0000-000000000005';
    RAISE EXCEPTION 'append-only gateway event update unexpectedly succeeded';
  EXCEPTION WHEN object_not_in_prerequisite_state THEN
    NULL;
  END;

  BEGIN
    INSERT INTO company_gateway_events(
      company_id,thread_id,task_id,direction,event_type,platform,
      idempotency_key,actor,payload,policy_decision
    ) VALUES (
      '10000000-0000-0000-0000-000000000001',
      '10000000-0000-0000-0000-000000000004',
      '10000000-0000-0000-0000-000000000002',
      'inbound','message_received','slack','sha256:inbound-live',
      'gateway-live-worker','{}'::jsonb,'{}'::jsonb
    );
    RAISE EXCEPTION 'duplicate gateway idempotency key unexpectedly succeeded';
  EXCEPTION WHEN unique_violation THEN
    NULL;
  END;
END
$proof$;

SELECT json_build_object(
  'migration', '20260811030000__company_os_governed_gateway.sql',
  'status', (SELECT status FROM company_gateway_outbox WHERE id='10000000-0000-0000-0000-000000000007'),
  'events', (SELECT COUNT(*) FROM company_gateway_events WHERE company_id='10000000-0000-0000-0000-000000000001'),
  'receipts', (SELECT COUNT(*) FROM governance_events WHERE company_id='10000000-0000-0000-0000-000000000001' AND action LIKE 'gateway_%'),
  'append_only', true,
  'idempotency', true,
  'retry_scheduled', true
) AS gateway_e2e_proof;

ROLLBACK;
