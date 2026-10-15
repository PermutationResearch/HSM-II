#!/usr/bin/env python3
"""Focused migration/trigger/RLS checks on an owned, temporary PostgreSQL cluster.
No existing server or database is targeted. Not live HTTP/full-schema verification.
Set PG_BIN to a PostgreSQL bin directory if the binaries are not on PATH.
"""
from contextlib import contextmanager
from pathlib import Path
import os
import shutil
import subprocess
import tempfile
import uuid

ROOT = Path(__file__).resolve().parents[1]
DB = "world_grant_adversarial"


def pg_binary(name):
    configured = os.environ.get("PG_BIN")
    if configured:
        path = Path(configured) / name
        if not path.is_file():
            raise RuntimeError(f"PG_BIN does not contain {name}")
        return str(path)
    found = shutil.which(name)
    if found:
        return found
    for root in ("/opt/homebrew/opt", "/usr/local/opt"):
        for directory in sorted(Path(root).glob("postgresql*/bin"), reverse=True):
            path = directory / name
            if path.is_file():
                return str(path)
    raise RuntimeError(f"Cannot find {name}; set PG_BIN to PostgreSQL's bin directory")


def command(args, **kwargs):
    result = subprocess.run(args, text=True, capture_output=True, **kwargs)
    if result.returncode:
        raise RuntimeError(result.stdout + result.stderr)
    return result.stdout


@contextmanager
def disposable_sql():
    binaries = {name: pg_binary(name) for name in ("initdb", "pg_ctl", "psql")}
    # An explicit short temp root keeps PostgreSQL Unix socket paths portable.
    root = Path(tempfile.mkdtemp(prefix="wg-", dir="/tmp")).resolve()
    data, socket = root / "data", root / "socket"
    socket.mkdir(mode=0o700)
    marker = root / "owner"
    token = uuid.uuid4().hex
    marker.write_text(token)
    started = False
    succeeded = False
    env = {key: value for key, value in os.environ.items() if not key.startswith("PG")}
    try:
        command([binaries["initdb"], "-D", str(data), "-U", "fixture_owner",
                 "--auth-local=trust", "--auth-host=reject", "--no-locale", "-E", "UTF8"], env=env)
        command([binaries["pg_ctl"], "-D", str(data), "-l", str(root / "postgres.log"),
                 "-o", f"-k {socket} -p 55439 -c listen_addresses=''", "-w", "start"], env=env)
        started = True

        def sql(body, database=DB):
            if marker.read_text() != token:
                raise RuntimeError("Refusing SQL: disposable cluster ownership marker changed")
            return command([binaries["psql"], "-h", str(socket), "-p", "55439", "-U",
                            "fixture_owner", "-d", database, "-v", "ON_ERROR_STOP=1",
                            "-X", "-q", "-A", "-t"], input=body, env=env)

        actual_data = Path(sql("SHOW data_directory", "postgres").strip()).resolve()
        if actual_data != data.resolve():
            raise RuntimeError("Refusing SQL: server does not belong to disposable cluster")
        sql(f"CREATE DATABASE {DB};", "postgres")
        print("PASS: verified owned disposable cluster; created fresh database")
        yield sql
        succeeded = True
    finally:
        if started:
            command([binaries["pg_ctl"], "-D", str(data), "-m", "immediate", "-w", "stop"], env=env)
        if succeeded:
            shutil.rmtree(root)
        else:
            print(f"Fixture diagnostics preserved at {root}")


def main():
    with disposable_sql() as sql:
        sql('''
        DO $$ BEGIN IF NOT EXISTS(SELECT FROM pg_roles WHERE rolname='hsm_company_runtime') THEN CREATE ROLE hsm_company_runtime; END IF; IF NOT EXISTS(SELECT FROM pg_roles WHERE rolname='hsm_company_readonly') THEN CREATE ROLE hsm_company_readonly; END IF; END $$;
        CREATE TABLE companies(id uuid PRIMARY KEY);
        CREATE TABLE company_agents(company_id uuid, id uuid, name text, adapter_type text, PRIMARY KEY(company_id,id));
        CREATE TABLE agent_bindings(company_id uuid, label text);
        CREATE FUNCTION app_current_company_id() RETURNS uuid LANGUAGE sql STABLE AS $$
         SELECT nullif(current_setting('app.company_id',true),'')::uuid $$;
        INSERT INTO companies VALUES ('00000000-0000-0000-0000-000000000001'),('00000000-0000-0000-0000-000000000002');
        INSERT INTO company_agents VALUES
         ('00000000-0000-0000-0000-000000000001','00000000-0000-0000-0000-000000000011','agent-one','model'),
         ('00000000-0000-0000-0000-000000000002','00000000-0000-0000-0000-000000000022','agent-two','model');
        INSERT INTO agent_bindings VALUES ('00000000-0000-0000-0000-000000000001','bound-agent');
        ''')
        human = (ROOT/'migrations/20261001100000__human_only_decisions.sql').read_text()
        sql(human[human.index('CREATE OR REPLACE FUNCTION'):human.index('\nDO $$')])
        for file in ['20261008010000__living_world.sql', '20261008040000__world_call_grants.sql']:
            sql((ROOT/'migrations'/file).read_text())
        print('PASS: both world migrations applied with actual human-only trigger functions')
        base = "INSERT INTO company_world_call_grants(id,company_id,agent_id,name,snapshot,key_prefix,expires_at,remaining_calls,remaining_writes,issued_by,issued_by_membership_id,issued_governance) VALUES ('00000000-0000-0000-0000-000000000101','00000000-0000-0000-0000-000000000001','00000000-0000-0000-0000-000000000011','write-test','{}','team/',now()+interval '1 hour',10,10,'human','00000000-0000-0000-0000-000000000099','{}')"
        sql(base)
        sql(base.replace('000000000101','000000000202').replace('000000000001','000000000002').replace('000000000011','000000000022'))
        role = "SET ROLE hsm_company_runtime; SET app.company_id='00000000-0000-0000-0000-000000000001';"

        def rejected(label, statement, code='23514', prefix=role):
            escaped = statement.replace("'", "''")
            sql(prefix + f"""DO $$ BEGIN
              BEGIN EXECUTE '{escaped}'; EXCEPTION WHEN SQLSTATE '{code}' THEN RETURN; END;
              RAISE EXCEPTION 'unexpected success: %', '{label.replace(chr(39), chr(39)*2)}';
            END $$;""")
            print('PASS: rejected '+label)

        sql(role + "DO $$ BEGIN IF (SELECT count(*) FROM company_world_call_grants) <> 1 THEN RAISE EXCEPTION 'tenant leakage'; END IF; IF EXISTS(SELECT 1 FROM company_world_call_grants WHERE company_id<>app_current_company_id()) THEN RAISE EXCEPTION 'tenant leakage'; END IF; END $$;")
        print('PASS: runtime role reads only its tenant')
        rejected('cross-tenant insert',base.replace('000000000101','000000000303').replace('000000000001','000000000002').replace('000000000011','000000000022'),'42501')
        for principal in ['agent-one','bound-agent','run:example']:
            rejected('model issuance '+principal,base.replace('000000000101','000000000303').replace("'human'",repr(principal)))
        for field, value in [('remaining_calls','11'),('remaining_writes','11'),('expires_at',"expires_at+interval '1 hour'"),('expires_at',"expires_at-interval '1 minute'"),('agent_id',"'00000000-0000-0000-0000-000000000022'"),('key_prefix',"'other/'"),('snapshot',"'{\"changed\":true}'::jsonb"),('company_id',"'00000000-0000-0000-0000-000000000002'"),('issued_by',"'other-human'"),('name',"'other-name'")]:
            rejected('authority mutation '+field+'='+value,'UPDATE company_world_call_grants SET '+field+'='+value)
        sql(role + "UPDATE company_world_call_grants SET remaining_calls=9,remaining_writes=8; UPDATE company_world_call_grants SET revoked_by='human',revoked_at=now();")
        print('PASS: budget consumption and human revocation allowed')
        rejected('reactivation','UPDATE company_world_call_grants SET revoked_at=NULL,revoked_by=NULL')
        rejected('revocation replacement',"UPDATE company_world_call_grants SET revoked_at=now()+interval '1 hour'")
        rejected('negative budget','UPDATE company_world_call_grants SET remaining_calls=-1')
        rejected('runtime deletion','DELETE FROM company_world_call_grants','42501')
        rejected('readonly mutation','UPDATE company_world_call_grants SET remaining_calls=0','42501',"SET ROLE hsm_company_readonly; SET app.company_id='00000000-0000-0000-0000-000000000001';")
        print(sql("SELECT conname,pg_get_constraintdef(oid) FROM pg_constraint WHERE conrelid='company_world_call_grants'::regclass ORDER BY conname; SELECT tgname FROM pg_trigger WHERE tgrelid='company_world_call_grants'::regclass AND NOT tgisinternal ORDER BY tgname;"))
        print('PASS: focused SQL adversarial verification complete')


if __name__ == "__main__":
    main()
