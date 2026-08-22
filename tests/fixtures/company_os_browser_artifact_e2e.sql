\set ON_ERROR_STOP on

BEGIN;

INSERT INTO companies(id, slug, display_name)
VALUES (
  '20000000-0000-0000-0000-000000000001',
  'browser-artifact-e2e',
  'Browser Artifact E2E'
);

INSERT INTO tasks(id, company_id, title, display_number)
VALUES (
  '20000000-0000-0000-0000-000000000002',
  '20000000-0000-0000-0000-000000000001',
  'Browser artifact fixture task',
  1
);

INSERT INTO company_blob_artifacts(
  id, company_id, artifact_type, fil_one_bucket, fil_one_key,
  byte_size, content_type, task_id, run_id, metadata
) VALUES (
  '20000000-0000-0000-0000-000000000003',
  '20000000-0000-0000-0000-000000000001',
  'browser_screenshot',
  'fixture-bucket',
  'fixture/browser/20000000/screenshot.png',
  24,
  'image/png',
  '20000000-0000-0000-0000-000000000002',
  '20000000-0000-0000-0000-000000000004',
  '{"source_tool":"browser_browser_screenshot","browser_session_id":"fixture-session","content_sha256":"sha256:fixture","attempt_id":"attempt-fixture"}'::jsonb
);

DO $proof$
DECLARE
  artifact_count bigint;
  artifact_bytes integer;
  artifact_type text;
  artifact_task uuid;
  artifact_run uuid;
BEGIN
  SELECT COUNT(*), MAX(b.byte_size), MAX(b.artifact_type),
         (array_agg(b.task_id))[1], (array_agg(b.run_id))[1]
    INTO artifact_count, artifact_bytes, artifact_type, artifact_task, artifact_run
  FROM company_blob_artifacts AS b
  WHERE b.company_id='20000000-0000-0000-0000-000000000001';

  IF artifact_count <> 1
     OR artifact_bytes <> 24
     OR artifact_type <> 'browser_screenshot'
     OR artifact_task <> '20000000-0000-0000-0000-000000000002'
     OR artifact_run <> '20000000-0000-0000-0000-000000000004' THEN
    RAISE EXCEPTION 'browser artifact index lost run/task identity or byte metadata';
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM company_blob_artifacts
    WHERE metadata->>'browser_session_id'='fixture-session'
      AND metadata->>'attempt_id'='attempt-fixture'
      AND content_type='image/png'
  ) THEN
    RAISE EXCEPTION 'browser artifact provenance metadata is incomplete';
  END IF;
END
$proof$;

SELECT json_build_object(
  'status', 'passed',
  'artifact_type', 'browser_screenshot',
  'bytes', 24,
  'task_id', '20000000-0000-0000-0000-000000000002',
  'run_id', '20000000-0000-0000-0000-000000000004',
  'provenance', true
) AS browser_artifact_e2e_proof;

ROLLBACK;
