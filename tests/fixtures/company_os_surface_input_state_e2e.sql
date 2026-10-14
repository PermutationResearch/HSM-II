\set ON_ERROR_STOP on
INSERT INTO company_surface_documents(id,company_id,run_id,owner,provenance_kind,source_id,content,content_sha256)
VALUES('20000000-0000-0000-0000-000000000005','20000000-0000-0000-0000-000000000001',
 '20000000-0000-0000-0000-000000000003','agent','agent','agent',
 '{"schema":"hsm.company_os.surface.v0","kind":"openui_interactive","title":"Form","tree":{"type":"input","key":"form-details","label":"Details","maxLength":4096}}',repeat('a',64));
SET ROLE hsm_company_runtime;
BEGIN;
SELECT company_set_tenant_context('20000000-0000-0000-0000-000000000001');
INSERT INTO company_surface_input_state(company_id,surface_id,actor,node_key,input) VALUES
 ('20000000-0000-0000-0000-000000000001','20000000-0000-0000-0000-000000000005','operator-a','form-details','{"name":"Ada"}'),
 ('20000000-0000-0000-0000-000000000001','20000000-0000-0000-0000-000000000005','operator-b','form-details','{"name":"Bea"}');
DO $$ BEGIN
 IF (SELECT count(*) FROM company_surface_input_state WHERE company_id='20000000-0000-0000-0000-000000000001' AND surface_id='20000000-0000-0000-0000-000000000005' AND actor='operator-a') <> 1 THEN
  RAISE EXCEPTION 'API actor filter did not isolate values';
 END IF;
 IF (SELECT input FROM company_surface_input_state WHERE actor='operator-a') <> '{"name":"Ada"}' THEN
  RAISE EXCEPTION 'actor readback returned another operator value';
 END IF;
 BEGIN
  INSERT INTO company_surface_input_state VALUES('20000000-0000-0000-0000-000000000001','20000000-0000-0000-0000-000000000005','operator-a','too-long',repeat('🌎',1025),clock_timestamp());
  RAISE EXCEPTION 'oversize input accepted';
 EXCEPTION WHEN check_violation THEN NULL; END;
 BEGIN
  INSERT INTO company_surface_input_state VALUES('20000000-0000-0000-0000-000000000001','20000000-0000-0000-0000-000000000099','operator-a','absent','value',clock_timestamp());
  RAISE EXCEPTION 'missing Surface accepted';
 EXCEPTION WHEN foreign_key_violation THEN NULL; END;
END $$;
COMMIT;
BEGIN;
SELECT company_set_tenant_context('10000000-0000-0000-0000-000000000001');
DO $$ BEGIN
 IF EXISTS(SELECT 1 FROM company_surface_input_state) THEN RAISE EXCEPTION 'tenant RLS exposed another company'; END IF;
 BEGIN
  INSERT INTO company_surface_input_state VALUES('20000000-0000-0000-0000-000000000001','20000000-0000-0000-0000-000000000005','operator-a','foreign','value',clock_timestamp());
  RAISE EXCEPTION 'cross tenant write accepted';
 EXCEPTION WHEN insufficient_privilege THEN NULL; END;
END $$;
COMMIT;
BEGIN;
SELECT set_config('app.current_company_id','20000000-0000-0000-0000-000000000001',true);
DO $$ BEGIN
 IF app_current_company_id() IS NOT NULL OR EXISTS(SELECT 1 FROM company_surface_input_state) THEN
  RAISE EXCEPTION 'unsigned tenant context exposed inputs';
 END IF;
END $$;
COMMIT;
RESET ROLE;
