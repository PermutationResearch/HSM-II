BEGIN;

INSERT INTO companies(id,slug,display_name)
VALUES(
  '44000000-0000-0000-0000-000000000001',
  'desktop-schema-proof',
  'Desktop schema proof'
);
SELECT company_set_tenant_context('44000000-0000-0000-0000-000000000001');

INSERT INTO agent_runs(id,company_id,status,external_system)
VALUES(
  '44000000-0000-0000-0000-000000000002',
  '44000000-0000-0000-0000-000000000001',
  'running',
  'desktop-schema-proof'
);
INSERT INTO company_desktop_adapters(
  company_id,adapter_id,generation,platform,status,capabilities,
  protocol_version,last_heartbeat_at
)
VALUES(
  '44000000-0000-0000-0000-000000000001',
  '44000000-0000-0000-0000-000000000003',
  1,
  'windows',
  'healthy',
  '["observe","computer"]'::jsonb,
  'desktop_mcp_v1',
  clock_timestamp()
);
INSERT INTO company_desktop_frames(
  company_id,frame_id,run_id,adapter_id,adapter_generation,sequence,
  width,height,scale_factor,screenshot_digest,captured_at,expires_at
)
VALUES(
  '44000000-0000-0000-0000-000000000001',
  '44000000-0000-0000-0000-000000000004',
  '44000000-0000-0000-0000-000000000002',
  '44000000-0000-0000-0000-000000000003',
  1,
  1,
  1920,
  1080,
  1.0,
  'sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
  clock_timestamp(),
  clock_timestamp()+interval '30 seconds'
);
INSERT INTO company_desktop_ui_snapshots(
  company_id,snapshot_id,frame_id,run_id,adapter_id,adapter_generation,
  tree_digest,node_count,captured_at,expires_at
)
VALUES(
  '44000000-0000-0000-0000-000000000001',
  '44000000-0000-0000-0000-000000000005',
  '44000000-0000-0000-0000-000000000004',
  '44000000-0000-0000-0000-000000000002',
  '44000000-0000-0000-0000-000000000003',
  1,
  'sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb',
  12,
  clock_timestamp(),
  clock_timestamp()+interval '30 seconds'
);

DO $desktop_immutability$
BEGIN
  BEGIN
    UPDATE company_desktop_frames
       SET width=1280
     WHERE frame_id='44000000-0000-0000-0000-000000000004';
    RAISE EXCEPTION 'desktop frame geometry accepted an update';
  EXCEPTION WHEN SQLSTATE '55000' THEN NULL;
  END;
  BEGIN
    DELETE FROM company_desktop_frames
     WHERE frame_id='44000000-0000-0000-0000-000000000004';
    RAISE EXCEPTION 'desktop frame accepted a delete';
  EXCEPTION WHEN SQLSTATE '55000' THEN NULL;
  END;
  BEGIN
    UPDATE company_desktop_ui_snapshots
       SET node_count=13
     WHERE snapshot_id='44000000-0000-0000-0000-000000000005';
    RAISE EXCEPTION 'desktop UI snapshot evidence accepted an update';
  EXCEPTION WHEN SQLSTATE '55000' THEN NULL;
  END;
  BEGIN
    DELETE FROM company_desktop_ui_snapshots
     WHERE snapshot_id='44000000-0000-0000-0000-000000000005';
    RAISE EXCEPTION 'desktop UI snapshot accepted a delete';
  EXCEPTION WHEN SQLSTATE '55000' THEN NULL;
  END;

  UPDATE company_desktop_frames
     SET is_current=false
   WHERE frame_id='44000000-0000-0000-0000-000000000004';
  BEGIN
    UPDATE company_desktop_frames
       SET is_current=true
     WHERE frame_id='44000000-0000-0000-0000-000000000004';
    RAISE EXCEPTION 'superseded desktop frame identity was revived';
  EXCEPTION WHEN SQLSTATE '55000' THEN NULL;
  END;

  UPDATE company_desktop_ui_snapshots
     SET is_current=false
   WHERE snapshot_id='44000000-0000-0000-0000-000000000005';
  BEGIN
    UPDATE company_desktop_ui_snapshots
       SET is_current=true
     WHERE snapshot_id='44000000-0000-0000-0000-000000000005';
    RAISE EXCEPTION 'superseded desktop UI snapshot identity was revived';
  EXCEPTION WHEN SQLSTATE '55000' THEN NULL;
  END;
END
$desktop_immutability$;

DO $desktop_grants$
BEGIN
  IF has_table_privilege('hsm_company_runtime','company_desktop_frames','UPDATE')
     OR has_table_privilege('hsm_company_runtime','company_desktop_ui_snapshots','UPDATE')
     OR NOT has_column_privilege(
       'hsm_company_runtime','company_desktop_frames','is_current','UPDATE'
     )
     OR has_column_privilege(
       'hsm_company_runtime','company_desktop_frames','width','UPDATE'
     )
     OR NOT has_column_privilege(
       'hsm_company_runtime','company_desktop_ui_snapshots','is_current','UPDATE'
     )
     OR has_column_privilege(
       'hsm_company_runtime','company_desktop_ui_snapshots','node_count','UPDATE'
     ) THEN
    RAISE EXCEPTION 'desktop observation grants permit mutable evidence';
  END IF;
END
$desktop_grants$;

ROLLBACK;
