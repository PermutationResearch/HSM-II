\set ON_ERROR_STOP on
BEGIN;
INSERT INTO companies(id,slug,display_name) VALUES(gen_random_uuid(),'ask-probe','Example') RETURNING id AS cid \gset
INSERT INTO companies(id,slug,display_name) VALUES(gen_random_uuid(),'ask-bystander','Other') RETURNING id AS other \gset
INSERT INTO projects(company_id,title) VALUES(:'cid','Northwind') RETURNING id AS project \gset
INSERT INTO tasks(company_id,title,display_number) VALUES(:'other','Northwind private',1);
INSERT INTO tasks(company_id,title,display_number,project_id) VALUES(:'cid','Renewal',1,:'project') RETURNING id AS task \gset
INSERT INTO agent_runs(company_id,task_id) VALUES(:'cid',:'task') RETURNING id AS run \gset
INSERT INTO company_surface_documents(company_id,run_id,task_id,owner,provenance_kind,source_id,content,content_sha256)
VALUES(:'cid',:'run',:'task','owner','agent','renewal-doc','{"schema":"hsm.company_os.surface.v0","title":"Rate sheet"}',repeat('a',64));
SELECT gen_random_uuid() AS episode \gset
INSERT INTO company_decision_episodes(company_id,id,decision_key,task_id,dri_ref,open_document,open_digest,outcome_horizon_at,opened_at)
VALUES(:'cid',:'episode','renewal',:'task','owner',jsonb_build_object('company_id',:'cid','episode_id',:'episode',
 'task_id',:'task','goal_id',NULL,'dri_ref','owner','question','Renew today?','opened_at',now(),'outcome_horizon_at',now()),
 'sha256:'||repeat('1',64),now(),now());
INSERT INTO company_decision_episode_events(company_id,episode_id,sequence,event_kind,event_document,event_hash)
VALUES(:'cid',:'episode',1,'outcome_observed','{"kind":"outcome_observed","body":{"summary":"renewed"}}','sha256:'||repeat('2',64));
\set company_sql `cat src/company_os/schema_catalog/company_query.sql`
PREPARE company_ask(uuid,text,bigint,boolean) AS :company_sql;
EXECUTE company_ask(:'cid','What happened with Northwind?',5,true) \gset
SELECT 1 / ((
    :'record'::jsonb #>> '{task,id}' = :'task'
    AND :'record'::jsonb #>> '{entities,project}' = 'Northwind'
    AND :'record'::jsonb #>> '{documents,0,title}' = 'Rate sheet'
    AND :'record'::jsonb #>> '{decisions,0,id}' = :'episode'
    AND :'record'::jsonb #>> '{decisions,0,events,0,body,summary}' = 'renewed'
) IS TRUE)::int AS company_query_passed;
EXECUTE company_ask(:'cid','Northwind',5,false) \gset
SELECT 1 / ((
    :'record'::jsonb #>> '{task,id}' = :'task'
    AND :'record'::jsonb #>> '{documents,0,title}' = 'Rate sheet'
    AND :'record'::jsonb -> 'decisions' = '[]'::jsonb
) IS TRUE)::int AS shared_projection_passed;
EXECUTE company_ask(:'cid','renewed',5,false);
SELECT 1 / (:ROW_COUNT = 0)::int AS restricted_match_excluded;
EXECUTE company_ask(:'cid','renewed',5,true) \gset
SELECT 1 / ((:'record'::jsonb #>> '{task,id}' = :'task') IS TRUE)::int AS owner_match_passed;
INSERT INTO tasks(company_id,title,display_number) VALUES(:'cid','Unplanned',2);
EXECUTE company_ask(:'cid','planned',5,false);
SELECT 1 / (:ROW_COUNT = 0)::int AS partial_word_excluded;

INSERT INTO company_memory_entries_stored(company_id,scope,title,body)
VALUES(:'cid','shared','Operations','Frostline checks happen on Tuesday.') RETURNING id AS memory \gset
INSERT INTO company_memory_entries_stored(company_id,scope,title,body,valid_to,valid_from,is_latest) VALUES
(:'other','shared','Frostline','Other company',NULL,NULL,true),
(:'cid','shared','Frostline','Expired',now()-interval '1 day',NULL,true),
(:'cid','shared','Frostline','Future',NULL,now()+interval '1 day',true),
(:'cid','shared','Frostline','Superseded',NULL,NULL,false);
INSERT INTO company_agents(company_id,name,principal_kind) VALUES(:'cid','private-agent','model') RETURNING id AS agent \gset
INSERT INTO company_memory_entries_stored(company_id,scope,title,body,company_agent_id)
VALUES(:'cid','agent','Frostline','Agent private',:'agent');
EXECUTE company_ask(:'cid','Frostline',5,false) \gset
SELECT 1 / ((
    :'record'::jsonb ->> 'id' = :'memory'
    AND :'record'::jsonb ->> 'quote' = 'Frostline checks happen on Tuesday.'
) IS TRUE)::int AS current_shared_memory_only;

INSERT INTO company_surface_documents(company_id,run_id,owner,provenance_kind,source_id,content,content_sha256)
VALUES(:'cid',:'run','owner','agent','instructions',
    '{"schema":"hsm.company_os.surface.v0","kind":"note","title":"Guide","tree":{"type":"stack","key":"root","children":[{"type":"text","key":"field","text":"Kestrel needs inspection."}]}}',
    repeat('b',64)) RETURNING id AS guide \gset
SELECT company_set_tenant_context(:'cid');
SET LOCAL ROLE hsm_company_runtime;
EXECUTE company_ask(:'cid','Frostline',5,false) \gset
SELECT 1 / ((:'record'::jsonb ->> 'id' = :'memory') IS TRUE)::int AS runtime_memory_passed;
EXECUTE company_ask(:'cid','Kestrel',5,false) \gset
SELECT 1 / ((
    :'record'::jsonb ->> 'id' = :'guide'
    AND :'record'::jsonb ->> 'quote' = 'Kestrel needs inspection.'
    AND :'record'::jsonb ->> 'sha256' = repeat('b',64)
) IS TRUE)::int AS standalone_document_passed;
ROLLBACK;
