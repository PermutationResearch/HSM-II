#!/usr/bin/env python3
"""Prove run-story metadata permissions only in verifier-owned database lanes."""
import argparse
import hashlib
import json
import os
import re
import subprocess
import urllib.parse
import uuid
from pathlib import Path

from integration_runtime import workflow_environment
from native_proof import digest, save_report

READONLY = 'HSM_COMPANY_OS_READ_ONLY_DATABASE_URL'
MIGRATION = 'HSM_COMPANY_OS_MIGRATION_DATABASE_URL'
ROLES = {READONLY: 'hsm_company_readonly', MIGRATION: 'hsm_company_migration_owner'}
MIGRATION_FILE = '20261128230000__company_run_story_execution_metadata_readonly.sql'
COLUMNS = 'company_id, id, tool_key, status, flow, idempotency_key, created_at, updated_at'
METADATA_QUERY = f'SELECT {COLUMNS} FROM public.company_tool_executions WHERE FALSE;'
READY = 'story_readonly_probe_ready'
ACL_QUERY = """
SELECT jsonb_build_object(
    'table_acl', relation.relacl::text,
    'row_security', relation.relrowsecurity,
    'force_row_security', relation.relforcerowsecurity,
    'columns', (SELECT jsonb_agg(jsonb_build_object(
        'name', attribute.attname, 'acl', attribute.attacl::text) ORDER BY attribute.attnum)
        FROM pg_attribute attribute
        WHERE attribute.attrelid=relation.oid AND attribute.attnum>0 AND NOT attribute.attisdropped))
FROM pg_class relation JOIN pg_namespace namespace ON namespace.oid=relation.relnamespace
WHERE namespace.nspname='public' AND relation.relname='company_tool_executions';
"""


def require(condition, message):
    if not condition:
        raise ValueError(message)


def probe(environ, lane, statement):
    target = urllib.parse.urlsplit(environ[lane])
    env = {key: environ[key] for key in ('PATH', 'LANG', 'LC_ALL') if key in environ}
    env.update(PGHOST=target.hostname, PGPORT=str(target.port), PGUSER=target.username,
               PGPASSWORD=target.password, PGDATABASE=target.path[1:], PGCONNECT_TIMEOUT='5',
               PGOPTIONS='-c statement_timeout=10000')
    source = f"SET ROLE {ROLES[lane]};\nSELECT '{READY}';\n{statement}\n"
    result = subprocess.run(['psql', '-X', '-qAt', '-v', 'ON_ERROR_STOP=1', '-v', 'VERBOSITY=verbose'],
                            input=source, env=env, capture_output=True, text=True, timeout=20)
    require(READY in result.stdout.splitlines(), 'private SQL probe did not reach protected operation')
    return result


def allowed(result):
    require(result.returncode == 0, 'readonly metadata query failed')


def denied(result):
    require(result.returncode != 0 and re.search(r'\b42501:', result.stderr) is not None,
            'protected operation did not fail with SQLSTATE 42501')


def acl_snapshot(environ):
    result = probe(environ, MIGRATION, ACL_QUERY)
    allowed(result)
    value = json.loads(result.stdout.splitlines()[-1])
    require(isinstance(value, dict) and isinstance(value.get('columns'), list),
            'execution metadata ACL observation missing')
    return value


def permission_cases(environ, checks, prefix):
    allowed(probe(environ, READONLY, METADATA_QUERY))
    checks[prefix + 'metadata_read'] = True
    statements = {
        'encrypted_args_denied': 'SELECT encrypted_args FROM public.company_tool_executions WHERE FALSE;',
        'resume_token_denied': 'SELECT resume_token FROM public.company_tool_executions WHERE FALSE;',
        'insert_denied': "INSERT INTO public.company_tool_executions (id,company_id,tool_key,status) "
                         "SELECT '00000000-0000-0000-0000-000000000001'::uuid, "
                         "'00000000-0000-0000-0000-000000000002'::uuid,'readonly-proof','success' WHERE FALSE;",
        'update_denied': 'UPDATE public.company_tool_executions SET status=status WHERE FALSE;',
        'delete_denied': 'DELETE FROM public.company_tool_executions WHERE FALSE;',
    }
    for name, statement in statements.items():
        denied(probe(environ, READONLY, statement))
        checks[prefix + name] = True


def run(evidence_root, mutation_check, environ=None):
    environ = dict(os.environ if environ is None else environ)
    kind, _ = workflow_environment(environ)
    migration = Path(__file__).resolve().parents[2] / 'migrations' / MIGRATION_FILE
    require(migration.is_file(), 'forward permission migration missing')
    evidence_root = Path(evidence_root).resolve()
    evidence_root.mkdir(parents=True, exist_ok=True, mode=0o700)
    evidence = evidence_root / (kind + '-' + str(uuid.uuid4()))
    evidence.mkdir(mode=0o700)
    report = {'schema': 'hsm.macos_workspace_pilot.story_readonly.v1', 'passed': False,
              'database_lane': kind, 'scope': 'execution metadata SQL permissions; not API acceptance',
              'driver_sha256': digest(__file__), 'migration_sha256': digest(migration),
              'mutation_requested': mutation_check, 'checks': {},
              'runtime_integration': 'not_enabled_by_driver'}
    try:
        original_acl = acl_snapshot(environ)
        report['original_acl_sha256'] = hashlib.sha256(
            json.dumps(original_acl, sort_keys=True).encode()).hexdigest()
        permission_cases(environ, report['checks'], 'initial_')
        if mutation_check:
            try:
                allowed(probe(environ, MIGRATION,
                              f'REVOKE SELECT ({COLUMNS}) ON public.company_tool_executions '
                              'FROM hsm_company_readonly;'))
                denied(probe(environ, READONLY, METADATA_QUERY))
                report['checks']['removed_fix_reproduces_42501'] = True
            finally:
                allowed(probe(environ, MIGRATION, migration.read_text()))
                report['checks']['acl_restored'] = acl_snapshot(environ) == original_acl
                require(report['checks']['acl_restored'], 'execution metadata ACL was not restored exactly')
            permission_cases(environ, report['checks'], 'restored_')
        report['passed'] = all(report['checks'].values()) and len(report['checks']) == (14 if mutation_check else 6)
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        report['error'] = type(error).__name__ + ': ' + str(error)
    finally:
        save_report(evidence / 'story-readonly.json', report)
    return report, evidence


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--evidence-dir', type=Path, required=True)
    parser.add_argument('--mutation-check', action='store_true')
    args = parser.parse_args()
    try:
        report, evidence = run(args.evidence_dir, args.mutation_check)
    except (OSError, ValueError) as error:
        print(json.dumps({'passed': False, 'error': type(error).__name__ + ': ' + str(error)}))
        return 1
    print(json.dumps({'passed': report['passed'], 'database_lane': report['database_lane'],
                      'evidence': str(evidence), 'checks': len(report['checks']), 'error': report.get('error')}))
    return 0 if report['passed'] else 1


if __name__ == '__main__':
    raise SystemExit(main())
