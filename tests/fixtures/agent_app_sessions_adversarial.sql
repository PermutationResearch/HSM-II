-- Probes for 20261007150000__agent_app_sessions.sql. Runs in one transaction
-- and rolls back. Each check RAISEs NOTICE 'PASS …' or aborts with 'FAIL …'.
--
-- Run as a superuser against a database with every migration applied, e.g. a
-- `_sqlx_test_*` replay on the non-archiving test cluster (never 5432):
--   psql -h 127.0.0.1 -p 5499 -U hsm -d _sqlx_test_agent_app \
--        -q -f tests/fixtures/agent_app_sessions_adversarial.sql
\set ON_ERROR_STOP 1
BEGIN;

CREATE FUNCTION pg_temp.h(t TEXT) RETURNS TEXT LANGUAGE sql IMMUTABLE
    AS $$ SELECT encode(sha256(convert_to(btrim(t),'UTF8')),'hex') $$;
CREATE FUNCTION pg_temp.ok(cond BOOLEAN, label TEXT) RETURNS VOID LANGUAGE plpgsql AS $$
BEGIN
    IF cond IS DISTINCT FROM TRUE THEN RAISE EXCEPTION 'FAIL %', label; END IF;
    RAISE NOTICE 'PASS %', label;
END $$;
-- Run a statement that must fail with the given SQLSTATE.
CREATE FUNCTION pg_temp.refuses(stmt TEXT, state TEXT, label TEXT) RETURNS VOID LANGUAGE plpgsql AS $$
BEGIN
    BEGIN
        EXECUTE stmt;
    EXCEPTION WHEN others THEN
        IF SQLSTATE = state THEN RAISE NOTICE 'PASS % (%)', label, SQLSTATE; RETURN; END IF;
        RAISE EXCEPTION 'FAIL % expected % got %: %', label, state, SQLSTATE, SQLERRM;
    END;
    RAISE EXCEPTION 'FAIL % expected % but statement succeeded', label, state;
END $$;

CREATE TEMP TABLE seed(k TEXT PRIMARY KEY, v UUID);

DO $$
DECLARE
    company UUID; owner_agent UUID; human UUID; membership UUID; device UUID; dauth UUID;
    member_human UUID; member_membership UUID; member_device UUID; member_dauth UUID;
BEGIN
    INSERT INTO companies(slug,display_name) VALUES('agent-app-probe','agent-app-probe') RETURNING id INTO company;
    INSERT INTO company_agents(company_id,name,role,status) VALUES(company,'owner','owner','active') RETURNING id INTO owner_agent;
    INSERT INTO human_identities(display_name) VALUES('Approver') RETURNING id INTO human;
    INSERT INTO company_human_memberships(company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id)
        VALUES(company,human,'owner','company_agent',owner_agent) RETURNING id INTO membership;
    INSERT INTO human_devices(human_identity_id,display_name,public_key_base64,key_thumbprint)
        VALUES(human,'Desk',encode('\x0101010101010101010101010101010101010101010101010101010101010101'::bytea,'base64'),repeat('a',64)) RETURNING id INTO device;
    INSERT INTO company_device_authorizations(company_id,membership_id,device_id,approved_by_principal_kind,approved_by_principal_id,approval_source)
        VALUES(company,membership,device,'company_agent',owner_agent,'owner_approval') RETURNING id INTO dauth;
    INSERT INTO human_identities(display_name) VALUES('Member') RETURNING id INTO member_human;
    INSERT INTO company_human_memberships(company_id,human_identity_id,role,approved_by_principal_kind,approved_by_principal_id)
        VALUES(company,member_human,'member','company_agent',owner_agent) RETURNING id INTO member_membership;
    INSERT INTO human_devices(human_identity_id,display_name,public_key_base64,key_thumbprint)
        VALUES(member_human,'Member desk',encode('\x0202020202020202020202020202020202020202020202020202020202020202'::bytea,'base64'),repeat('b',64)) RETURNING id INTO member_device;
    INSERT INTO company_device_authorizations(company_id,membership_id,device_id,approved_by_principal_kind,approved_by_principal_id,approval_source)
        VALUES(company,member_membership,member_device,'company_agent',owner_agent,'owner_approval') RETURNING id INTO member_dauth;
    INSERT INTO seed VALUES('company',company),('membership',membership),('dauth',dauth),('member_dauth',member_dauth);
    PERFORM company_set_tenant_context(company);
END $$;

-- Helper: issue an agent-app session with defaults.
CREATE FUNCTION pg_temp.issue(name TEXT, key UUID, client TEXT, scopes TEXT[], tag TEXT,
                              dauth_key TEXT DEFAULT 'dauth')
RETURNS TABLE(agent_id UUID, scopes_out TEXT[], replaced INTEGER, replayed BOOLEAN)
LANGUAGE sql AS $$
    SELECT i.agent_id, i.scopes, i.replaced_sessions, i.replayed
      FROM company_human_agent_app_session_issue(
          (SELECT v FROM seed WHERE k='company'), (SELECT v FROM seed WHERE k=dauth_key),
          name, key, client, 'Probe Client', 'http://127.0.0.1:33418/callback',
          'https://mcp.example.test/mcp', scopes,
          pg_temp.h('hsmp_access_'||tag), pg_temp.h('hsmp_refresh_'||tag)) AS i
$$;

-- P1 issue with a chosen subset; scopes normalized.
DO $$
DECLARE r RECORD; c UUID := (SELECT v FROM seed WHERE k='company');
BEGIN
    SELECT * INTO r FROM pg_temp.issue('agent-app-00000000000000000001',
        '00000000-0000-0000-0000-00000000000a', 'https://client.example/meta.json',
        ARRAY[' company_os:tasks','company_os:customers','company_os:tasks'], 'a');
    INSERT INTO seed VALUES('app_a', r.agent_id);
    PERFORM pg_temp.ok(r.scopes_out = ARRAY['company_os:customers','company_os:tasks'], 'P1 scopes sorted+deduped');
    PERFORM pg_temp.ok(r.replaced = 0 AND r.replayed = false, 'P1 first grant is not a replay');
    PERFORM pg_temp.ok((SELECT count(*) FROM company_delegations WHERE company_id=c AND grantee_id=r.agent_id AND status='active') = 2, 'P1 one delegation per chosen scope');
    PERFORM pg_temp.ok((SELECT adapter_type='agent-app' AND adapter_config->>'resource'='https://mcp.example.test/mcp'
                          AND adapter_config->>'client_id'='https://client.example/meta.json'
                          FROM company_agents WHERE id=r.agent_id), 'P1 worker records client and resource');
    PERFORM pg_temp.ok((SELECT count(*) FROM company_cli_refresh_credentials p JOIN company_principal_tokens t ON t.id=p.token_id
                         WHERE t.principal_id=r.agent_id) = 1, 'P1 refresh purpose recorded once');
END $$;

-- P2 resolver honours chosen scopes only.
DO $$
DECLARE c UUID := (SELECT v FROM seed WHERE k='company');
BEGIN
    PERFORM pg_temp.ok(EXISTS(SELECT 1 FROM company_active_delegation_legacy_v18(c,'agent-app-00000000000000000001','company_os:tasks',false)), 'P2 chosen scope resolves');
    PERFORM pg_temp.ok(NOT EXISTS(SELECT 1 FROM company_active_delegation_legacy_v18(c,'agent-app-00000000000000000001','company_os:memory',false)), 'P2 unchosen scope does not resolve');
END $$;

-- P3 CLI and agent-app sessions do not replace each other.
DO $$
DECLARE c UUID := (SELECT v FROM seed WHERE k='company'); cli RECORD;
BEGIN
    SELECT * INTO cli FROM company_human_cli_session_issue(c,(SELECT v FROM seed WHERE k='dauth'),
        'companyos-cli-00000000000000000001','00000000-0000-0000-0000-0000000000c1',
        pg_temp.h('hsmp_cli_access'),pg_temp.h('hsmp_cli_refresh'));
    INSERT INTO seed VALUES('cli', cli.agent_id);
    PERFORM pg_temp.ok(cli.replaced_sessions = 0, 'P3 CLI login does not count agent apps as replaced');
    PERFORM pg_temp.ok((SELECT status FROM company_agents WHERE id=(SELECT v FROM seed WHERE k='app_a'))='active', 'P3 agent app survives CLI login');
    PERFORM pg_temp.ok(EXISTS(SELECT 1 FROM company_active_delegation_legacy_v18(c,'companyos-cli-00000000000000000001','company_os:memory',false)), 'P3 CLI still gets all seven scopes');
END $$;

-- P4 same client replaces; another client coexists; CLI untouched.
DO $$
DECLARE r RECORD; other RECORD; c UUID := (SELECT v FROM seed WHERE k='company');
BEGIN
    SELECT * INTO r FROM pg_temp.issue('agent-app-00000000000000000002',
        '00000000-0000-0000-0000-00000000000b', 'https://client.example/meta.json', ARRAY['company_os:memory'], 'b');
    PERFORM pg_temp.ok(r.replaced = 1, 'P4 same client replaces previous session');
    PERFORM pg_temp.ok((SELECT status FROM company_agents WHERE id=(SELECT v FROM seed WHERE k='app_a'))='inactive', 'P4 replaced worker deactivated');
    PERFORM pg_temp.ok(NOT EXISTS(SELECT 1 FROM company_principal_tokens WHERE principal_id=(SELECT v FROM seed WHERE k='app_a') AND status='active'), 'P4 replaced tokens revoked');
    SELECT * INTO other FROM pg_temp.issue('agent-app-00000000000000000003',
        '00000000-0000-0000-0000-00000000000c', 'https://other.example/client', ARRAY['company_os:tools'], 'c');
    PERFORM pg_temp.ok(other.replaced = 0, 'P4 a different client does not replace');
    PERFORM pg_temp.ok((SELECT status FROM company_agents WHERE id=r.agent_id)='active', 'P4 first client session still live');
    PERFORM pg_temp.ok((SELECT status FROM company_agents WHERE id=(SELECT v FROM seed WHERE k='cli'))='active', 'P4 CLI session still live');
    INSERT INTO seed VALUES('app_b', r.agent_id), ('app_c', other.agent_id);
END $$;

-- P5 idempotency: same key + client replays; same key for another client refused.
DO $$
DECLARE r RECORD;
BEGIN
    SELECT * INTO r FROM pg_temp.issue('agent-app-00000000000000000004',
        '00000000-0000-0000-0000-00000000000b', 'https://client.example/meta.json', ARRAY['company_os:memory'], 'b2');
    PERFORM pg_temp.ok(r.replayed AND r.replaced = 1, 'P5 same key replays and reissues');
END $$;
SELECT pg_temp.refuses($q$SELECT * FROM pg_temp.issue('agent-app-00000000000000000005',
    '00000000-0000-0000-0000-00000000000b','https://evil.example/meta.json',ARRAY['company_os:memory'],'e')$q$,
    'HC409', 'P5 key reused for another client');

-- P6 input validation.
SELECT pg_temp.refuses($q$SELECT * FROM pg_temp.issue('agent-app-00000000000000000006',gen_random_uuid(),'https://client.example/meta.json',ARRAY[]::TEXT[],'v1')$q$, '22023', 'P6 empty scopes');
SELECT pg_temp.refuses($q$SELECT * FROM pg_temp.issue('agent-app-00000000000000000006',gen_random_uuid(),'https://client.example/meta.json',ARRAY['company_os:policy'],'v2')$q$, '22023', 'P6 scope outside the agent app set');
SELECT pg_temp.refuses($q$SELECT * FROM pg_temp.issue('agent-app-00000000000000000006',gen_random_uuid(),'https://client.example',ARRAY['company_os:tasks'],'v3')$q$, '22023', 'P6 client_id without a path');
SELECT pg_temp.refuses($q$SELECT * FROM pg_temp.issue('agent-app-00000000000000000006',gen_random_uuid(),'https://u@client.example/x',ARRAY['company_os:tasks'],'v4')$q$, '22023', 'P6 client_id with userinfo');
SELECT pg_temp.refuses($q$SELECT * FROM pg_temp.issue('companyos-cli-00000000000000000006',gen_random_uuid(),'https://client.example/meta.json',ARRAY['company_os:tasks'],'v5')$q$, '22023', 'P6 CLI-shaped worker name');
SELECT pg_temp.refuses($q$SELECT * FROM company_human_agent_app_session_issue((SELECT v FROM seed WHERE k='company'),(SELECT v FROM seed WHERE k='dauth'),'agent-app-00000000000000000006',gen_random_uuid(),'https://client.example/meta.json','Probe','http://evil.example/cb','https://mcp.example.test/mcp',ARRAY['company_os:tasks'],pg_temp.h('x1'),pg_temp.h('x2'))$q$, '22023', 'P6 non-loopback http redirect');
SELECT pg_temp.refuses($q$SELECT * FROM company_human_agent_app_session_issue((SELECT v FROM seed WHERE k='company'),(SELECT v FROM seed WHERE k='dauth'),'agent-app-00000000000000000006',gen_random_uuid(),'https://client.example/meta.json','Probe','https://client.example/cb#frag','https://mcp.example.test/mcp',ARRAY['company_os:tasks'],pg_temp.h('x1'),pg_temp.h('x2'))$q$, '22023', 'P6 redirect with fragment');

-- P7 a member cannot approve.
SELECT pg_temp.refuses($q$SELECT * FROM pg_temp.issue('agent-app-00000000000000000007',gen_random_uuid(),'https://client.example/meta.json',ARRAY['company_os:tasks'],'m','member_dauth')$q$, '42501', 'P7 member approver refused');

-- P8 stored-shape CHECK.
SELECT pg_temp.refuses($q$INSERT INTO company_delegations(company_id,grantor,grantee,action_scope,expires_at,metadata,grantor_kind,grantor_id,grantee_kind,grantee_id,parent_delegation_id,depth,redelegable)
    VALUES((SELECT v FROM seed WHERE k='company'),'x','agent-app-00000000000000000002','company_os:policy',now()+interval '1 day',
           jsonb_build_object('grant_source','human_agent_app_grant','client_id','https://client.example/meta.json'),
           'human_membership',(SELECT v FROM seed WHERE k='membership'),'company_agent',(SELECT v FROM seed WHERE k='app_b'),NULL,0,false)$q$,
    '23514', 'P8 agent-app branch refuses a non-agent-app scope');
SELECT pg_temp.refuses($q$INSERT INTO company_delegations(company_id,grantor,grantee,action_scope,expires_at,metadata,grantor_kind,grantor_id,grantee_kind,grantee_id,parent_delegation_id,depth,redelegable)
    VALUES((SELECT v FROM seed WHERE k='company'),'x','agent-app-00000000000000000002','company_os:tasks',now()+interval '1 day',
           jsonb_build_object('grant_source','human_agent_app_grant'),
           'human_membership',(SELECT v FROM seed WHERE k='membership'),'company_agent',(SELECT v FROM seed WHERE k='app_b'),NULL,0,false)$q$,
    '23514', 'P8 agent-app branch requires an https client_id');
SELECT pg_temp.refuses($q$INSERT INTO company_delegations(company_id,grantor,grantee,action_scope,expires_at,metadata,grantor_kind,grantor_id,grantee_kind,grantee_id,parent_delegation_id,depth,redelegable)
    VALUES((SELECT v FROM seed WHERE k='company'),'x','agent-app-00000000000000000002','company_os:tasks',now()+interval '1 day',
           jsonb_build_object('grant_source','human_agent_app_grant','client_id','https://client.example/meta.json'),
           'human_membership',(SELECT v FROM seed WHERE k='membership'),'company_agent',(SELECT v FROM seed WHERE k='app_b'),NULL,0,true)$q$,
    '23514', 'P8 agent-app grants are not redelegable');

-- P9 refresh lifecycle works for agent apps; an access token is not a refresh token.
DO $$
DECLARE c UUID := (SELECT v FROM seed WHERE k='company'); t RECORD; a RECORD;
BEGIN
    SELECT * INTO t FROM company_cli_authenticate_refresh_token(c, pg_temp.h('hsmp_refresh_c'), false);
    PERFORM pg_temp.ok(t.principal = 'agent-app-00000000000000000003', 'P9 agent-app refresh token authenticates');
    PERFORM pg_temp.ok(NOT EXISTS(SELECT 1 FROM company_cli_authenticate_refresh_token(c, pg_temp.h('hsmp_access_c'), false)), 'P9 access token is not accepted as refresh');
    SELECT * INTO a FROM company_cli_access_token_issue_authenticated(c, 'agent-app-00000000000000000003', pg_temp.h('hsmp_access_c2'), pg_temp.h('hsmp_refresh_c'));
    PERFORM pg_temp.ok(a.id IS NOT NULL, 'P9 refresh issues a new access token');
    PERFORM pg_temp.ok(EXISTS(SELECT 1 FROM company_cli_refresh_token_rotate_authenticated(c, t.token_id, pg_temp.h('hsmp_refresh_c2'), 'agent-app-00000000000000000003', pg_temp.h('hsmp_refresh_c'))), 'P9 refresh token rotates');
    PERFORM pg_temp.ok(EXISTS(SELECT 1 FROM company_cli_authenticate_refresh_token(c, pg_temp.h('hsmp_refresh_c2'), false)), 'P9 rotated refresh token authenticates');
END $$;

-- P12 replaying a redeemed code revokes exactly the session it minted.
DO $$
DECLARE r RECORD; keep RECORD; ex UUID; c UUID := (SELECT v FROM seed WHERE k='company');
BEGIN
    SELECT * INTO r FROM pg_temp.issue('agent-app-00000000000000000012',
        '00000000-0000-0000-0000-000000000012', 'https://replay.example/client', ARRAY['company_os:tasks'], 'r12');
    SELECT * INTO keep FROM pg_temp.issue('agent-app-00000000000000000013',
        '00000000-0000-0000-0000-000000000013', 'https://bystander.example/client', ARRAY['company_os:tasks'], 'r13');
    INSERT INTO host_agent_app_auth_exchanges(client_id,redirect_uri,resource,code_hash,code_challenge,scopes,company_id,
        device_authorization_id,grant_idempotency_key,session_id,grant_receipt_id,grant_envelope,expires_at)
    VALUES('https://replay.example/client','http://127.0.0.1:1/cb','https://mcp.example.test/mcp',repeat('f',64),repeat('A',43),
        ARRAY['company_os:tasks'],c,(SELECT v FROM seed WHERE k='dauth'),gen_random_uuid(),r.agent_id,gen_random_uuid(),'enc:v2:x',
        clock_timestamp()+interval '5 minutes') RETURNING id INTO ex;
    BEGIN
        PERFORM company_agent_app_code_replay_revoke(ex);
        RAISE EXCEPTION 'FAIL P12 unredeemed code must not be revocable as replayed';
    EXCEPTION WHEN insufficient_privilege THEN
        RAISE NOTICE 'PASS P12 unredeemed code is not revocable as replayed (42501)';
    END;
    UPDATE host_agent_app_auth_exchanges SET exchanged_at=clock_timestamp() WHERE id=ex;
    PERFORM pg_temp.ok(company_agent_app_code_replay_revoke(ex) = 1, 'P12 replay revokes one worker');
    PERFORM pg_temp.ok((SELECT status FROM company_agents WHERE id=r.agent_id)='inactive', 'P12 replayed session deactivated');
    PERFORM pg_temp.ok(NOT EXISTS(SELECT 1 FROM company_principal_tokens WHERE principal_id=r.agent_id AND status='active'), 'P12 replayed session tokens revoked');
    PERFORM pg_temp.ok((SELECT status FROM company_agents WHERE id=keep.agent_id)='active', 'P12 other sessions untouched');
END $$;

-- P10 demoting the approver lapses agent-app, CLI and desktop sessions.
DO $$
DECLARE c UUID := (SELECT v FROM seed WHERE k='company'); desktop RECORD;
BEGIN
    SELECT * INTO desktop FROM company_human_desktop_agent_token_issue(
        c, (SELECT v FROM seed WHERE k='dauth'), pg_temp.h('hsmp_desktop'), 30);
    PERFORM pg_temp.ok((SELECT status FROM company_agents WHERE id=desktop.agent_id)='active', 'P10 desktop agent live before demotion');
    UPDATE company_human_memberships SET role='member' WHERE id=(SELECT v FROM seed WHERE k='membership');
    PERFORM pg_temp.ok((SELECT status FROM company_agents WHERE id=desktop.agent_id)='inactive', 'P10 desktop agent still lapses (20261006210000 preserved)');
    PERFORM pg_temp.ok((SELECT count(*) FROM company_agents WHERE company_id=c AND adapter_type='agent-app' AND status='active') = 0, 'P10 agent-app workers deactivated on demotion');
    PERFORM pg_temp.ok((SELECT status FROM company_agents WHERE id=(SELECT v FROM seed WHERE k='cli'))='inactive', 'P10 CLI worker deactivated on demotion');
    PERFORM pg_temp.ok(NOT EXISTS(SELECT 1 FROM company_principal_tokens t JOIN company_agents a ON a.id=t.principal_id
                                   WHERE a.company_id=c AND a.adapter_type='agent-app' AND t.status='active'), 'P10 agent-app tokens revoked');
    PERFORM pg_temp.ok(NOT EXISTS(SELECT 1 FROM company_cli_authenticate_refresh_token(c, pg_temp.h('hsmp_refresh_c2'), false)), 'P10 lapsed refresh token no longer authenticates');
END $$;

-- P11 exchange table shape.
DO $$
BEGIN
    INSERT INTO host_agent_app_auth_exchanges(client_id,redirect_uri,resource,code_hash,code_challenge,scopes,company_id,
        device_authorization_id,grant_idempotency_key,session_id,grant_receipt_id,grant_envelope,expires_at)
    VALUES('https://client.example/meta.json','http://127.0.0.1:1/cb','https://mcp.example.test/mcp',repeat('c',64),repeat('A',43),
        ARRAY['company_os:tasks'],gen_random_uuid(),gen_random_uuid(),gen_random_uuid(),gen_random_uuid(),gen_random_uuid(),'enc:v2:x',
        clock_timestamp()+interval '5 minutes');
    PERFORM pg_temp.ok(true, 'P11 valid exchange row accepted');
END $$;
SELECT pg_temp.refuses($q$INSERT INTO host_agent_app_auth_exchanges(client_id,redirect_uri,resource,code_hash,code_challenge,scopes,company_id,
    device_authorization_id,grant_idempotency_key,session_id,grant_receipt_id,grant_envelope,expires_at)
    VALUES('https://client.example/meta.json','http://127.0.0.1:1/cb','https://mcp.example.test/mcp',repeat('d',64),repeat('A',43),
    ARRAY['company_os:policy'],gen_random_uuid(),gen_random_uuid(),gen_random_uuid(),gen_random_uuid(),gen_random_uuid(),'enc:v2:x',
    clock_timestamp()+interval '5 minutes')$q$, '23514', 'P11 exchange scope outside set refused');
SELECT pg_temp.refuses($q$INSERT INTO host_agent_app_auth_exchanges(client_id,redirect_uri,resource,code_hash,code_challenge,scopes,company_id,
    device_authorization_id,grant_idempotency_key,session_id,grant_receipt_id,grant_envelope,expires_at)
    VALUES('https://client.example/meta.json','http://127.0.0.1:1/cb','https://mcp.example.test/mcp',repeat('e',64),repeat('A',43),
    ARRAY['company_os:tasks'],gen_random_uuid(),gen_random_uuid(),gen_random_uuid(),gen_random_uuid(),gen_random_uuid(),'enc:v2:x',
    clock_timestamp()+interval '1 hour')$q$, '23514', 'P11 exchange TTL over 10 minutes refused');

ROLLBACK;
