#!/usr/bin/env python3
"""Prove runtime revision-history reads without changing schema or privileges."""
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
from server_baseline import redact

RUNTIME = 'HSM_COMPANY_OS_DATABASE_URL'
MIGRATION = 'HSM_COMPANY_OS_MIGRATION_DATABASE_URL'
ROLES = {RUNTIME: 'hsm_company_runtime', MIGRATION: 'hsm_company_migration_owner'}
TABLE = 'public.governance_events_stored'
READY = 'governance_revision_probe_ready'
ACL_QUERY = f"""SELECT jsonb_build_object('acl',relacl::text,'owner',relowner,
    'rls',relrowsecurity,'force_rls',relforcerowsecurity)
    FROM pg_class WHERE oid='{TABLE}'::regclass;"""


def require(condition, message):
    if not condition:
        raise ValueError(message)


def literal(value):
    return "'" + str(value).replace("'", "''") + "'"


def probe(environ, lane, statement, company=None):
    target = urllib.parse.urlsplit(environ[lane])
    env = {key: environ[key] for key in ('PATH', 'LANG', 'LC_ALL') if key in environ}
    env.update(PGHOST=target.hostname, PGPORT=str(target.port), PGUSER=target.username,
               PGPASSWORD=target.password, PGDATABASE=target.path[1:], PGCONNECT_TIMEOUT='5',
               PGOPTIONS='-c statement_timeout=10000')
    context = f'SELECT public.company_set_tenant_context({literal(company)}::uuid);\n' if company else ''
    source = f"SET ROLE {ROLES[lane]};\nBEGIN;\n{context}SELECT '{READY}';\n{statement}\nCOMMIT;\n"
    result = subprocess.run(['psql', '-X', '-qAt', '-v', 'ON_ERROR_STOP=1', '-v', 'VERBOSITY=verbose'],
                            input=source, env=env, capture_output=True, text=True, timeout=20)
    require(READY in result.stdout.splitlines(), 'SQL probe did not reach protected operation: ' + result.stderr[-600:])
    return result


def allowed(result):
    require(result.returncode == 0, 'private SQL operation failed: ' + result.stderr[-600:])


def denied(result):
    require(result.returncode != 0 and re.search(r'\b42501:', result.stderr) is not None,
            'operation did not fail with SQLSTATE 42501: ' + result.stderr[-600:])


def sql_json(result):
    allowed(result)
    return json.loads([row for row in result.stdout.splitlines() if row.strip()][-1])


def seed(environ):
    fixture = {name: str(uuid.uuid4()) for name in
               ('company', 'other_company', 'revision', 'old', 'current', 'foreign')}
    allowed(probe(environ, MIGRATION, '\n'.join(
        f"INSERT INTO public.companies(id,slug,display_name) VALUES({literal(fixture[key])}::uuid,"
        f"{literal('revision-read-proof-' + fixture[key])},'Private revision read proof');"
        for key in ('company', 'other_company'))))
    for company_key, names in [('company', ('old', 'current')), ('other_company', ('foreign',))]:
        company = fixture[company_key]
        statements = []
        if company_key == 'company':
            statements.append("INSERT INTO public.company_retention_policies"
                              "(company_id,policy_key,subject_type,retention_days,action) VALUES("
                              f"{literal(company)}::uuid,'private-revision-proof','governance_events',1,'archive');")
        for name in names:
            subject = str(uuid.uuid4()) if name == 'current' else fixture['revision']
            created = "now()-interval '400 days'" if name == 'old' else 'now()'
            statements.append("INSERT INTO public.governance_events"
                              "(id,company_id,actor,action,subject_type,subject_id,payload,severity,origin,created_at) VALUES("
                              f"{literal(fixture[name])}::uuid,{literal(company)}::uuid,'private-revision-proof',"
                              f"'governance_revision_candidate','macos_workspace_policy',{literal(subject)},"
                              f"'{{\"phase\":\"candidate\"}}'::jsonb,'info','system',{created});")
        allowed(probe(environ, MIGRATION, '\n'.join(statements), company))
    return fixture


def head_query(fixture, locking=False):
    company, revision = literal(fixture['company']), literal(fixture['revision'])
    key = literal(fixture['company'] + ':macos_workspace_policy:' + fixture['revision'])
    suffix = ' FOR UPDATE OF e' if locking else ''
    return f"""SELECT pg_advisory_xact_lock(hashtextextended({key},83));
SELECT json_build_object('id',e.id,'phase',e.payload->>'phase')
FROM {TABLE} e
WHERE e.company_id={company}::uuid AND e.subject_type='macos_workspace_policy' AND e.subject_id={revision}
  AND e.origin='system' AND e.action LIKE 'governance_revision_%'
  AND NOT EXISTS(SELECT 1 FROM {TABLE} successor
      WHERE successor.company_id=e.company_id AND successor.subject_type=e.subject_type
        AND successor.subject_id=e.subject_id AND successor.origin='system'
        AND successor.payload->>'previousEventId'=e.id::text)
LIMIT 1{suffix};"""


def run(evidence_root, mutation_check, environ=None):
    environ = dict(os.environ if environ is None else environ)
    kind, _ = workflow_environment(environ)
    source = Path(__file__).resolve().parents[2] / 'src/company_os/governance_revisions.rs'
    evidence_root = Path(evidence_root).resolve()
    evidence_root.mkdir(parents=True, exist_ok=True, mode=0o700)
    evidence = evidence_root / (kind + '-' + str(uuid.uuid4()))
    evidence.mkdir(mode=0o700)
    hidden = [environ[key] for key in ROLES]
    hidden.extend(urllib.parse.urlsplit(value).password for value in hidden.copy())
    report = {'schema': 'hsm.macos_workspace_pilot.governance_revision_read.v1', 'passed': False,
              'database_lane': kind, 'scope': 'private SQL read/locking contract; not API acceptance or tenant RLS',
              'driver_sha256': digest(__file__), 'source_helper_sha256': digest(source),
              'mutation_requested': mutation_check, 'checks': {}, 'runtime_integration': 'not_enabled_by_driver'}
    try:
        original = sql_json(probe(environ, MIGRATION, ACL_QUERY))
        report['original_acl_sha256'] = hashlib.sha256(json.dumps(original, sort_keys=True).encode()).hexdigest()
        fixture = seed(environ)
        report['fixture'] = fixture
        company = fixture['company']
        rows = sql_json(probe(environ, RUNTIME,
            f"SELECT json_agg(id ORDER BY id) FROM {TABLE} WHERE company_id={literal(company)}::uuid;", company))
        require(rows == sorted([fixture['old'], fixture['current']]), 'explicit-company raw history read mismatch')
        report['checks']['runtime_explicit_company_read'] = True
        old = literal(fixture['old']) + '::uuid'
        retention = sql_json(probe(environ, RUNTIME,
            f"SELECT json_build_array((SELECT count(*) FROM public.governance_events WHERE id={old}),"
            f"(SELECT count(*) FROM {TABLE} WHERE company_id={literal(company)}::uuid AND id={old}));", company))
        require(retention == [0, 1], 'retained predecessor was lost or ordinary retention was bypassed')
        report['checks']['retention_independent_history'] = True
        expected = {'id': fixture['old'], 'phase': 'candidate'}
        require(sql_json(probe(environ, RUNTIME, head_query(fixture), company)) == expected,
                'nonlocking head read under advisory lock failed')
        report['checks']['advisory_locked_head_read'] = True
        for name, statement in {
            'update_denied': f"UPDATE {TABLE} SET payload='{{}}'::jsonb WHERE FALSE;",
            'delete_denied': f'DELETE FROM {TABLE} WHERE FALSE;',
        }.items():
            denied(probe(environ, RUNTIME, statement, company))
            report['checks'][name] = True
        if mutation_check:
            denied(probe(environ, RUNTIME, head_query(fixture, locking=True), company))
            report['checks']['for_update_reproduces_42501'] = True
            require(sql_json(probe(environ, RUNTIME, head_query(fixture), company)) == expected,
                    'restored nonlocking head read failed')
            report['checks']['nonlocking_read_restored'] = True
        report['checks']['acl_unchanged'] = sql_json(probe(environ, MIGRATION, ACL_QUERY)) == original
        require(report['checks']['acl_unchanged'], 'history permissions or RLS changed')
        report['passed'] = all(report['checks'].values()) and len(report['checks']) == (8 if mutation_check else 6)
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        report['error'] = redact(type(error).__name__ + ': ' + str(error), hidden)
    finally:
        save_report(evidence / 'governance-revision.json', report)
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
