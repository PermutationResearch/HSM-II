from pathlib import Path
import os, json, subprocess, tempfile, shutil, signal, hashlib, time
HERE=Path(__file__).resolve().parent
BIN=Path(os.environ.get('HSM_TEST_PG_BIN','/opt/homebrew/opt/postgresql@16/bin')); REPORT=Path(os.environ.get('PAPERCUT_AUTH_PROOF_REPORT','/private/tmp/papercut-round3-auth-sql-proof.json'))
BASELINE=HERE/'auth-principal-discovery-baseline-functions.json'
CANDIDATE=HERE.parents[1]/'migrations'/'20261013020000__human_principal_discovery_parity.sql'
free=shutil.disk_usage('/private/tmp').free
if free < 2*1024**3:
 REPORT.write_text(json.dumps({'status':'resource-floor-abort','free_bytes':free,'required_bytes':2*1024**3,'cluster_started':False},indent=2)+'\n');print(REPORT.read_text());raise SystemExit(2)
base=json.loads(BASELINE.read_text())
functions={r['signature']:r['definition'] for r in base['records'][1:]}
candidate=CANDIDATE.read_text()
work=Path(tempfile.mkdtemp(prefix='papercut-auth-parity-',dir='/private/tmp'));work.chmod(0o700);(work/'socket').mkdir(mode=0o700)
pgdata=work/'data';env={'PATH':str(BIN)+':/usr/bin:/bin','LC_ALL':'C','TMPDIR':str(work),'PGHOST':str(work/'socket'),'PGPORT':'55439','PGCONNECT_TIMEOUT':'5','PGDATABASE':'fixture','PGUSER':'fixture_bootstrap'}
records=[]; started=False; failures=[]; start=time.time()
A='11111111-1111-4111-8111-111111111111';B='22222222-2222-4222-8222-222222222222'
H='33333333-3333-4333-8333-333333333333';M='44444444-4444-4444-8444-444444444444';D='55555555-5555-4555-8555-555555555555';DA='66666666-6666-4666-8666-666666666666';AG='77777777-7777-4777-8777-777777777777';AB='88888888-8888-4888-8888-888888888888'
TH='aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa';TA='bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb';TB='cccccccc-cccc-4ccc-8ccc-cccccccccccc'
hashes={k:hashlib.sha256(('fixture-'+k).encode()).hexdigest() for k in ['human','agent','binding','ambiguous']}
def run(args,input=None,timeout=15,check=True):
 r=subprocess.run([str(a) for a in args],env=env,input=input,text=True,capture_output=True,timeout=timeout)
 if check and r.returncode:raise RuntimeError('fixture command failed: '+r.stderr[-3000:])
 return r

def sql(db,user,text,expect_error=None):
 e=env.copy();e['PGDATABASE']=db;e['PGUSER']=user
 r=subprocess.run([str(BIN/'psql'),'-X','-q','-A','-t','-v','ON_ERROR_STOP=1','-v','VERBOSITY=verbose'],env=e,input=text,text=True,capture_output=True,timeout=8)
 if expect_error:
  if r.returncode==0 or expect_error not in r.stderr:raise AssertionError(f'expected {expect_error}, got exit{r.returncode}: {r.stderr[-1200:]}')
  return []
 if r.returncode:raise RuntimeError('fixture SQL failed: '+r.stderr[-3000:])
 return [v for v in r.stdout.splitlines() if v.strip()]

def owner(db,text):return sql(db,'fixture_bootstrap','SET ROLE hsm_company_migration_owner;\n'+text)

def setup(db,candidate_first=False):
 run([BIN/'createdb',db])
 schema="""
REVOKE ALL ON SCHEMA public FROM PUBLIC;
GRANT USAGE,CREATE ON SCHEMA public TO hsm_company_migration_owner;
GRANT USAGE ON SCHEMA public TO hsm_company_runtime,hsm_company_readonly,fixture_inner_guard,fixture_no_acl;
SET ROLE hsm_company_migration_owner;
CREATE TABLE companies(id UUID PRIMARY KEY);
CREATE TABLE company_tenant_context_guard(singleton BOOLEAN PRIMARY KEY DEFAULT TRUE CHECK(singleton), signing_secret UUID NOT NULL DEFAULT gen_random_uuid());
INSERT INTO company_tenant_context_guard(singleton) VALUES(TRUE);
CREATE TABLE company_agents(id UUID PRIMARY KEY, company_id UUID NOT NULL REFERENCES companies, name TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'active');
CREATE TABLE agent_bindings(id UUID PRIMARY KEY, company_id UUID NOT NULL REFERENCES companies,label TEXT NOT NULL,status TEXT NOT NULL DEFAULT 'active');
CREATE TABLE human_identities(id UUID PRIMARY KEY,status TEXT NOT NULL DEFAULT 'active');
CREATE TABLE company_human_memberships(id UUID PRIMARY KEY,company_id UUID NOT NULL REFERENCES companies,human_identity_id UUID NOT NULL REFERENCES human_identities,status TEXT NOT NULL DEFAULT 'active',role TEXT NOT NULL DEFAULT 'member',authorization_version BIGINT NOT NULL DEFAULT 7);
CREATE TABLE human_devices(id UUID PRIMARY KEY,human_identity_id UUID NOT NULL REFERENCES human_identities,status TEXT NOT NULL DEFAULT 'active');
CREATE TABLE company_device_authorizations(id UUID PRIMARY KEY,company_id UUID NOT NULL REFERENCES companies,membership_id UUID NOT NULL REFERENCES company_human_memberships,device_id UUID NOT NULL REFERENCES human_devices,status TEXT NOT NULL DEFAULT 'active',expires_at TIMESTAMPTZ);
CREATE TABLE company_principal_tokens(id UUID PRIMARY KEY,company_id UUID NOT NULL REFERENCES companies,principal TEXT NOT NULL,principal_kind TEXT NOT NULL,principal_id UUID NOT NULL,token_hash TEXT NOT NULL,status TEXT NOT NULL DEFAULT 'active',expires_at TIMESTAMPTZ,device_authorization_id UUID,authorization_version BIGINT,last_used_at TIMESTAMPTZ);
CREATE TABLE company_cli_refresh_credentials(token_id UUID PRIMARY KEY REFERENCES company_principal_tokens);
REVOKE ALL ON ALL TABLES IN SCHEMA public FROM PUBLIC;
ALTER TABLE company_agents ENABLE ROW LEVEL SECURITY;
ALTER TABLE agent_bindings ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_human_memberships ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_device_authorizations ENABLE ROW LEVEL SECURITY;
ALTER TABLE company_principal_tokens ENABLE ROW LEVEL SECURITY;
"""
 owner_funcs='\n'.join(functions[k].rstrip().rstrip(';')+';\n' for k in ['app_current_company_id()','company_set_tenant_context(uuid)','company_authenticate_principal_token(uuid,text,boolean)','company_find_active_principal_token(text)'])
 acl="""
REVOKE ALL ON FUNCTION app_current_company_id(),company_set_tenant_context(UUID),company_authenticate_principal_token(UUID,TEXT,BOOLEAN),company_find_active_principal_token(TEXT) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION app_current_company_id(),company_set_tenant_context(UUID),company_authenticate_principal_token(UUID,TEXT,BOOLEAN),company_find_active_principal_token(TEXT) TO hsm_company_runtime,hsm_company_readonly;
-- Narrow EXEC-only adversary reaches the function's independent session-role
-- guard. It receives no table access or tenant-setting/auth capability.
GRANT EXECUTE ON FUNCTION app_current_company_id(),company_find_active_principal_token(TEXT) TO fixture_inner_guard;
"""
 sql(db,'fixture_bootstrap',schema+owner_funcs+(candidate.rstrip().rstrip(';')+';\n' if candidate_first else '')+acl)
 reset(db)

def reset(db):
 owner(db,f"""
TRUNCATE company_cli_refresh_credentials,company_principal_tokens,company_device_authorizations,human_devices,company_human_memberships,human_identities,agent_bindings,company_agents,companies;
INSERT INTO companies VALUES('{A}'),('{B}');
INSERT INTO human_identities VALUES('{H}','active');
INSERT INTO company_human_memberships VALUES('{M}','{A}','{H}','active','member',7);
INSERT INTO human_devices VALUES('{D}','{H}','active');
INSERT INTO company_device_authorizations VALUES('{DA}','{A}','{M}','{D}','active',clock_timestamp()+interval '1 day');
INSERT INTO company_agents VALUES('{AG}','{A}','fixture-agent','active');
INSERT INTO agent_bindings VALUES('{AB}','{A}','fixture-binding','active');
INSERT INTO company_principal_tokens(id,company_id,principal,principal_kind,principal_id,token_hash,expires_at,device_authorization_id,authorization_version) VALUES
('{TH}','{A}','human-membership:{M}','human_membership','{M}','{hashes['human']}',clock_timestamp()+interval '1 day','{DA}',7),
('{TA}','{A}','fixture-agent','company_agent','{AG}','{hashes['agent']}',clock_timestamp()+interval '1 day',NULL,NULL),
('{TB}','{A}','fixture-binding','agent_binding','{AB}','{hashes['binding']}',clock_timestamp()+interval '1 day',NULL,NULL);
""")

def pair(db,role,key='human',tenant=None):
 pre=f"SELECT company_set_tenant_context('{tenant}');" if tenant else ''
 rows=sql(db,role,f"BEGIN READ ONLY;{pre}SELECT count(*) FROM company_find_active_principal_token('{hashes[key]}');SELECT count(*) FROM company_authenticate_principal_token('{A}','{hashes[key]}',FALSE);ROLLBACK;")
 rows=[r for r in rows if r.strip()];return tuple(int(r) for r in rows)

def check(db,phase,case,role,expected,mutate=None,key='human'):
 reset(db)
 if mutate:owner(db,mutate)
 got=pair(db,role,key)
 if got!=expected:raise AssertionError(f'{phase}/{role}/{case}: expected {expected}, got{got}')
 records.append({'phase':phase,'role':role,'case':case,'find_count':got[0],'authenticate_false_count':got[1],'passed':True})

def suite(db,phase,fixed):
 roles=['fixture_runtime','fixture_readonly'];valid=(1,1) if fixed else (0,1)
 negative=[
 ('token-revoked',f"UPDATE company_principal_tokens SET status='revoked' WHERE id='{TH}';"),
 ('token-expired',f"UPDATE company_principal_tokens SET expires_at=clock_timestamp()-interval '1 day' WHERE id='{TH}';"),
 ('identity-inactive',f"UPDATE human_identities SET status='inactive' WHERE id='{H}';"),
 ('membership-revoked',f"UPDATE company_human_memberships SET status='revoked' WHERE id='{M}';"),
 ('device-grant-revoked',f"UPDATE company_device_authorizations SET status='revoked' WHERE id='{DA}';"),
 ('device-grant-expired',f"UPDATE company_device_authorizations SET expires_at=clock_timestamp()-interval '1 day' WHERE id='{DA}';"),
 ('device-grant-wrong-company',f"UPDATE company_device_authorizations SET company_id='{B}' WHERE id='{DA}';"),
 ('device-grant-wrong-membership',f"INSERT INTO company_human_memberships VALUES('99999999-9999-4999-8999-999999999999','{A}','{H}','active','member',7);UPDATE company_device_authorizations SET membership_id='99999999-9999-4999-8999-999999999999' WHERE id='{DA}';"),
 ('authorization-version-stale',f"UPDATE company_human_memberships SET authorization_version=8 WHERE id='{M}';"),
 ('refresh-purpose-credential',f"INSERT INTO company_cli_refresh_credentials VALUES('{TH}');"),
 ]
 for role in roles:
  capabilities=sql(db,role,"SELECT json_build_object('runtime',pg_has_role(current_user,'hsm_company_runtime','MEMBER'),'readonly',pg_has_role(current_user,'hsm_company_readonly','MEMBER'),'superuser',(SELECT rolsuper FROM pg_roles WHERE rolname=current_user),'raw_select',has_table_privilege(current_user,'company_principal_tokens','SELECT'),'raw_update',has_table_privilege(current_user,'company_principal_tokens','UPDATE'))::text;")
  cap=json.loads(capabilities[0]);assert not cap['superuser'] and not cap['raw_select'] and not cap['raw_update'];assert cap['runtime']!=cap['readonly']
  records.append({'phase':phase,'role':role,'case':'exclusive-capability-no-raw-privileges','metadata':cap,'passed':True})
  check(db,phase,'valid-human',role,valid)
  check(db,phase,'existing-agent',role,(1,1),key='agent')
  check(db,phase,'existing-binding',role,(1,1),key='binding')
  for case,mutation in negative:check(db,phase,case,role,(0,0),mutation)
  # Exact authFALSE parity: raw device status is enforced by downstream scope
  # helpers, not by either principal authentication/discovery function.
  check(db,phase,'raw-device-inactive-parity-not-downstream-proof',role,valid,f"UPDATE human_devices SET status='inactive' WHERE id='{D}';")
  reset(db)
  rows=sql(db,role,f"BEGIN READ ONLY;SELECT company_set_tenant_context('{B}');SELECT count(*) FROM company_find_active_principal_token('{hashes['human']}');ROLLBACK;")
  assert rows==['0'];records.append({'phase':phase,'role':role,'case':'wrong-signed-tenant-no-candidates','passed':True})
  sql(db,role,f"BEGIN READ ONLY;SELECT company_set_tenant_context('{B}');SELECT * FROM company_authenticate_principal_token('{A}','{hashes['human']}',FALSE);ROLLBACK;",expect_error='42501')
  records.append({'phase':phase,'role':role,'case':'wrong-signed-tenant-authentication-denied','sqlstate':'42501','passed':True})
  rows=sql(db,role,"BEGIN READ ONLY;SELECT count(*) FROM company_find_active_principal_token('invalid-shape');ROLLBACK;");assert rows==['0']
  sql(db,role,f"BEGIN READ ONLY;SELECT * FROM company_authenticate_principal_token('{A}','invalid-shape',FALSE);ROLLBACK;",expect_error='22023')
  records.append({'phase':phase,'role':role,'case':'invalid-hash-no-discovery-auth22023','passed':True})
  reset(db)
  owner(db,f"INSERT INTO company_agents VALUES('99999999-9999-4999-8999-999999999999','{B}','fixture-ambiguity','active');INSERT INTO company_principal_tokens(id,company_id,principal,principal_kind,principal_id,token_hash) VALUES('dddddddd-dddd-4ddd-8ddd-dddddddddddd','{B}','fixture-ambiguity','company_agent','99999999-9999-4999-8999-999999999999','{hashes['agent']}');")
  rows=sql(db,role,f"BEGIN READ ONLY;SELECT count(*) FROM company_find_active_principal_token('{hashes['agent']}');ROLLBACK;");assert rows==['2']
  rows=sql(db,role,f"BEGIN READ ONLY;SELECT company_set_tenant_context('{A}');SELECT count(*),bool_and(company_id='{A}'::uuid) FROM company_find_active_principal_token('{hashes['agent']}');ROLLBACK;");assert rows==['1|t']
  records.append({'phase':phase,'role':role,'case':'ambiguity-count2-and-bound-tenant-no-leak','passed':True})
  reset(db);before=owner(db,'SELECT json_agg(row_to_json(token) ORDER BY id)::text FROM company_principal_tokens token;')[0]
  pair(db,role)
  after=owner(db,'SELECT json_agg(row_to_json(token) ORDER BY id)::text FROM company_principal_tokens token;')[0];assert before==after
  records.append({'phase':phase,'role':role,'case':'read-only-verification-preserves-token-rows','passed':True})
 reset(db)
 sql(db,'fixture_inner_guard',f"BEGIN READ ONLY;SELECT * FROM company_find_active_principal_token('{hashes['human']}');ROLLBACK;",expect_error='42501')
 records.append({'phase':phase,'role':'fixture_inner_guard','case':'execute-only-untrusted-session-role-denied','sqlstate':'42501','passed':True})
 sql(db,'fixture_no_acl',f"BEGIN READ ONLY;SELECT * FROM company_find_active_principal_token('{hashes['human']}');ROLLBACK;",expect_error='42501')
 records.append({'phase':phase,'role':'fixture_no_acl','case':'no-function-acl-denied','sqlstate':'42501','passed':True})
 meta=owner(db,"SELECT json_build_object('stable',provolatile='s','definer',prosecdef,'owner',pg_get_userbyid(proowner),'search_path',proconfig)::text FROM pg_proc WHERE oid='public.company_find_active_principal_token(text)'::regprocedure;")[0]
 m=json.loads(meta);assert m['stable'] and m['definer'] and m['owner']=='hsm_company_migration_owner';records.append({'phase':phase,'case':'function-authority-properties-preserved','metadata':m,'passed':True})

signal.signal(signal.SIGTERM,lambda *_: (_ for _ in ()).throw(KeyboardInterrupt()))
try:
 run([BIN/'initdb','-D',pgdata,'-U','fixture_bootstrap','--auth=trust','--no-locale','--encoding=UTF8'],timeout=15)
 with (pgdata/'postgresql.conf').open('a') as f:f.write("\nlisten_addresses=''\nshared_buffers='8MB'\nmax_connections=12\nunix_socket_directories='"+str(work/'socket')+"'\nport=55439\nfsync=off\nsynchronous_commit=off\nfull_page_writes=off\n")
 run([BIN/'pg_ctl','-D',pgdata,'-l',work/'postgres.log','-w','-t','10','start']);started=True
 run([BIN/'createdb','fixture'])
 sql('fixture','fixture_bootstrap',"CREATE ROLE hsm_company_migration_owner NOLOGIN NOSUPERUSER NOBYPASSRLS;CREATE ROLE hsm_company_runtime NOLOGIN NOSUPERUSER NOBYPASSRLS;CREATE ROLE hsm_company_readonly NOLOGIN NOSUPERUSER NOBYPASSRLS;CREATE ROLE fixture_runtime LOGIN NOSUPERUSER NOBYPASSRLS IN ROLE hsm_company_runtime;CREATE ROLE fixture_readonly LOGIN NOSUPERUSER NOBYPASSRLS IN ROLE hsm_company_readonly;CREATE ROLE fixture_inner_guard LOGIN NOSUPERUSER NOBYPASSRLS;CREATE ROLE fixture_no_acl LOGIN NOSUPERUSER NOBYPASSRLS;")
 setup('upgrade');suite('upgrade','installed-baseline',False)
 owner('upgrade',candidate.rstrip().rstrip(';')+';\n');suite('upgrade','baseline-then-candidate-upgrade',True)
 setup('fresh_candidate',True);suite('fresh_candidate','fresh-candidate',True)
 status='passed'
except BaseException as exc:
 status='failed';failures.append({'type':type(exc).__name__,'message':str(exc)});raise
finally:
 stopped=True
 if started:
  try:run([BIN/'pg_ctl','-D',pgdata,'-w','-t','10','stop','-m','fast']);
  except BaseException as exc:stopped=False;failures.append({'cleanup':str(exc)})
 if stopped:shutil.rmtree(work)
 result={'schema':'papercut.auth_sql_parity_proof.v1','status':locals().get('status','failed'),'free_bytes_preflight':free,'duration_seconds':round(time.time()-start,3),'records':records,'cases_passed':len(records),'failures':failures,'cluster_started':started,'cluster_stopped':stopped,'owned_directory_removed':stopped,'production_mutations':False,'scope':'Tiny isolated schema fixture using exact installed baseline functions, signed tenant-context functions and proposed forward find function. Not complete migrations, application engine, current credential diagnosis, or live deployment.','source_artifacts':[str(BASELINE),str(CANDIDATE)],'candidate_sha256':hashlib.sha256(CANDIDATE.read_bytes()).hexdigest(),'limitations':['No complete fresh/upgrade migration replay or SQLx application integration.','Actual current discovery401cause remains unconfirmed after restricted metadata query denied.','Raw human device status remains downstream scope policy, explicitly outside these helpers.','The fixture owner seeds/toggles only fixture rows; ordinary runtime/readonly LOGIN roles have no raw token table privileges. EXEC-only adversary receives no table access and validates independent inner role guard.','No provider call, grant/adoption, credential issuance or shared DB/schema writes.']}
 REPORT.write_text(json.dumps(result,indent=2)+'\n');print(json.dumps({'report':str(REPORT),'status':result['status'],'cases_passed':len(records),'cluster_stopped':stopped,'owned_directory_removed':stopped,'failures':failures,'duration_seconds':result['duration_seconds']}))
