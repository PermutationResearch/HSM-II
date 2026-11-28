#!/usr/bin/env python3
"""Run the fixed Mac diagnostic only against verifier-owned fresh/upgrade lanes."""
import argparse
import json
import os
import re
import secrets
import signal
import subprocess
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
from pathlib import Path

from boundary import native_interpreter
from native_proof import digest, save_report
from server_baseline import NoRedirect, collect, redact, valid_uuid, validate_origin

LANES = {
    'HSM_COMPANY_OS_DATABASE_URL': 'company_runtime_login',
    'HSM_COMPANY_OS_MIGRATION_DATABASE_URL': 'company_migration_login',
    'HSM_COMPANY_OS_EXECUTOR_DATABASE_URL': 'company_executor_login',
    'HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL': 'company_reconciler_login',
    'HSM_COMPANY_OS_READ_ONLY_DATABASE_URL': 'company_readonly_login',
}
RESERVED = ('workspace_baseline_admitted', 'workspace_baseline_tool_start',
            'workspace_baseline_tool_complete', 'workspace_baseline_terminal')


def refusal_receipts(capture, task_id, reason, status, after_seq):
    """Require a new, scoped ledger receipt for the observed HTTP refusal."""
    if not isinstance(capture, dict) or capture.get('task_id') != task_id:
        raise ValueError('refusal readback task scope mismatch')
    rows = capture.get('events')
    matched = []
    for row in rows if isinstance(rows, list) else []:
        if not isinstance(row, dict) or row.get('event_type') != 'dispatch_refused':
            continue
        payload = row.get('payload')
        if not isinstance(payload, dict) or payload.get('reason') != reason:
            continue
        detail = payload.get('detail')
        if (not isinstance(detail, dict) or detail.get('reason_code', detail.get('error')) != reason or
                payload.get('http_status') != status or not valid_uuid(row.get('id')) or
                type(row.get('seq')) is not int or row['seq'] <= after_seq):
            continue
        matched.append(row)
    if not matched:
        raise ValueError('refusal ledger receipt missing: ' + reason)
    return matched


def workflow_environment(environ):
    """Accept only the integration verifier's exact private lane contract."""
    if (environ.get('HSM_COMPANY_OS_IGNORE_ENV_FILES') != '1' or
            environ.get('HSM_COMPANY_OS_AUTO_MIGRATE') != '0'):
        raise ValueError('private workflow flags are required')
    kind = environ.get('HSM_INTEGRATION_DATABASE_KIND')
    if kind not in ('fresh', 'upgrade'):
        raise ValueError('private workflow database kind is required')
    targets = []
    for key, user in LANES.items():
        try:
            url = urllib.parse.urlsplit(environ.get(key, ''))
            port = url.port
        except ValueError:
            raise ValueError('private workflow database URLs are required') from None
        if (url.scheme not in ('postgres', 'postgresql') or url.hostname != '127.0.0.1' or
                not port or not 50000 <= port <= 65000 or url.path != '/integration_' + kind or
                url.username != user or not re.fullmatch('[a-f0-9]{48}', url.password or '') or
                url.query or url.fragment):
            raise ValueError('private workflow database URLs are required')
        targets.append((url.hostname, port))
    if len(set(targets)) != 1:
        raise ValueError('database lanes must share the private cluster')
    api = validate_origin(environ.get('HSM_CONSOLE_URL', ''))
    parsed = urllib.parse.urlsplit(api)
    if parsed.hostname != '127.0.0.1' or not 20000 <= parsed.port < 30000:
        raise ValueError('private workflow API address is required')
    return kind, api


class Api:
    def __init__(self, origin, bearer, platform):
        self.origin, self.bearer, self.principal = origin, bearer, platform
        self.company = None
        self.opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())

    def request(self, path, body=None, expected=200):
        headers = {'Authorization': 'Bearer ' + self.bearer,
                   'x-hsm-principal-token': self.principal, 'Content-Type': 'application/json'}
        if self.company:
            headers['x-hsm-principal-company-id'] = self.company
        request = urllib.request.Request(self.origin + path, headers=headers,
                                         data=None if body is None else json.dumps(body).encode())
        try:
            response = self.opener.open(request, timeout=10)
        except urllib.error.HTTPError as error:
            response = error
        with response:
            status = response.status
            data = response.read(4 * 1024 * 1024 + 1)
        if status != expected:
            raise ValueError(f'private API unexpected status {status}, expected {expected}')
        if len(data) > 4 * 1024 * 1024:
            raise ValueError('private API response exceeded bound')
        value = json.loads(data)
        if not isinstance(value, dict):
            raise ValueError('private API returned a non-object')
        return value


class OwnedServer:
    def __init__(self, binary, work, env, api):
        self.binary, self.work, self.env, self.api = binary, work, env, api
        self.process = None
        self.reader = None
        self.log = bytearray()
        self.outcomes = []

    def start(self, enabled):
        if self.process is not None:
            raise RuntimeError('owned server already running')
        env = dict(self.env)
        if enabled:
            env['HSM_MACOS_PACKAGE0_SELFTEST'] = '1'
        else:
            env.pop('HSM_MACOS_PACKAGE0_SELFTEST', None)
        port = urllib.parse.urlsplit(self.api.origin).port
        self.process = subprocess.Popen([str(self.binary), '--host', '127.0.0.1', '--port', str(port),
                                         '--config', env['HSMII_HOME']], cwd=self.work, env=env,
                                        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        process = self.process

        def drain():
            while chunk := process.stdout.read(4096):
                self.log.extend(chunk)
                del self.log[:-1024 * 1024]
        self.reader = threading.Thread(target=drain, name='package0-owned-server-log')
        self.reader.start()
        deadline = time.monotonic() + 120
        while time.monotonic() < deadline:
            if process.poll() is not None:
                raise RuntimeError('owned server exited before readiness')
            try:
                health = self.api.request('/api/company/health')
                if health.get('postgres_configured') is True and health.get('postgres_ok') is True:
                    return
            except (OSError, ValueError, urllib.error.URLError):
                pass
            time.sleep(0.2)
        raise RuntimeError('owned server readiness timed out')

    def stop(self):
        if self.process is None:
            return
        process = self.process
        requested = process.poll() is None
        forced = False
        if requested:
            process.terminate()
        try:
            code = process.wait(timeout=15)
        except subprocess.TimeoutExpired:
            forced = True
            process.kill()
            code = process.wait(timeout=5)
        self.reader.join(timeout=5)
        process.stdout.close()
        self.process = None
        outcome = {'pid': process.pid, 'exit_code': code, 'termination_requested': requested,
                   'forced_kill': forced, 'log_reader_joined': not self.reader.is_alive()}
        self.outcomes.append(outcome)
        if forced or self.reader.is_alive() or code not in (0, -signal.SIGTERM, 143):
            raise RuntimeError('owned server cleanup was not clean')


def run(binary, evidence_root, source_root, environ=None):
    environ = dict(os.environ if environ is None else environ)
    kind, origin = workflow_environment(environ)
    binary, source_root = Path(binary).resolve(), Path(source_root).resolve()
    if not binary.is_file() or not os.access(binary, os.X_OK):
        raise ValueError('an explicit built candidate binary is required')
    evidence_root = Path(evidence_root).resolve()
    evidence_root.mkdir(parents=True, exist_ok=True, mode=0o700)
    evidence = evidence_root / (kind + '-' + str(uuid.uuid4()))
    evidence.mkdir(mode=0o700)
    hidden = [environ[key] for key in LANES]
    hidden.extend(urllib.parse.urlsplit(environ[key]).password for key in LANES)
    bearer, platform = secrets.token_hex(32), secrets.token_hex(32)
    hidden.extend((bearer, platform))
    report = {'schema': 'hsm.macos_workspace_pilot.integration_runtime.v1', 'passed': False,
              'database_lane': kind, 'runtime_artifact_sha256': digest(binary),
              'driver_sha256': digest(Path(__file__)), 'checks': {},
              'runtime_integration': 'not_enabled_by_driver', 'cleanup': 'pending'}
    server = None
    try:
        with tempfile.TemporaryDirectory(prefix='mac-package0-integration-', dir='/private/tmp') as temporary:
            work = Path(temporary)
            env = {key: environ[key] for key in ('PATH', 'LANG', 'LC_ALL') if key in environ}
            env.update({key: environ[key] for key in LANES})
            env.update({'HOME': str(work / 'home'), 'TMPDIR': str(work), 'HSMII_HOME': str(work / 'hsmii'),
                        'HSM_COMPANY_OS_AUTH_HOME': str(work / 'auth'), 'APP_ENV': 'development',
                        'HSM_HARNESS_CHECKPOINT_DIR': str(work / 'checkpoints'),
                        'HSM_HARNESS_TOOL_CHECKPOINT_DIR': str(work / 'tool-checkpoints'),
                        'HSM_COMPANY_API_BEARER_TOKEN': bearer,
                        'HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN': platform,
                        'HSM_COMPANY_OS_PLATFORM_PRINCIPAL': 'package0-integration-platform',
                        'HSM_COMPANY_OS_IGNORE_ENV_FILES': '1', 'HSM_COMPANY_OS_AUTO_MIGRATE': '0',
                        'HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS':
                            environ.get('HSM_COMPANY_OS_ALLOW_UNPUBLISHED_MIGRATIONS', ''),
                        'HSM_COMPANY_OS_COMPANION': '1', 'HSM_CONSOLE_URL': origin,
                        'HSM_MACOS_PACKAGE0_PYTHON_PATH': str(native_interpreter()),
                        'HSM_MACOS_PACKAGE0_PYTHON_SHA256': digest(native_interpreter()), 'RUST_LOG': 'warn'})
            for key in ('HOME', 'HSMII_HOME', 'HSM_COMPANY_OS_AUTH_HOME',
                        'HSM_HARNESS_CHECKPOINT_DIR', 'HSM_HARNESS_TOOL_CHECKPOINT_DIR'):
                Path(env[key]).mkdir(mode=0o700)
            api = Api(origin, bearer, platform)
            server = OwnedServer(binary, work, env, api)
            try:
                server.start(False)
                created = api.request('/api/company/companies', {
                    'slug': 'mac-package0-' + uuid.uuid4().hex, 'display_name': 'Private Mac package 0 ' + kind,
                    'lifecycle': 'fixture', 'hsmii_home': str(work / 'company'),
                }, expected=201)
                company = created.get('company', {}).get('id')
                owner = created.get('bootstrap', {}).get('governance', {}).get('principal_token')
                if not valid_uuid(company) or not isinstance(owner, str) or not owner.startswith('hsmp_'):
                    raise ValueError('private bootstrap did not return owner authority')
                hidden.append(owner)
                save_report(evidence / 'bootstrap.json', redact(created, hidden))
                api.company, api.principal = company, owner
                task = api.request(f'/api/company/companies/{company}/tasks', {
                    'title': 'Fixed Mac package 0 integration self-test', 'owner_persona': 'owner',
                    'actor': 'owner', 'requires_human': False,
                    'specification': 'Fixed pinned diagnostic only. General runtime integration remains blocked.',
                }, expected=201).get('task', {}).get('id')
                if not valid_uuid(task):
                    raise ValueError('private task creation did not return task identity')
                receipt_cursor = 0
                receipt_ids = set()
                refusal_captures = []

                def read_refusal(reason, status):
                    nonlocal receipt_cursor
                    capture = api.request(f'/api/company/companies/{company}/tasks/{task}/events'
                                          f'?after_seq={receipt_cursor}&limit=2000')
                    matched = refusal_receipts(capture, task, reason, status, receipt_cursor)
                    ids = {row['id'] for row in matched}
                    if receipt_ids & ids:
                        raise ValueError('refusal ledger receipt was reused')
                    receipt_ids.update(ids)
                    receipt_cursor = max(row['seq'] for row in matched)
                    refusal_captures.append(capture)

                path = f'/api/company/companies/{company}/tasks/{task}/workspace-baseline-selftest'
                disabled = api.request(path, {'request_id': str(uuid.uuid4())}, expected=403)
                if disabled.get('reason_code') != 'workspace_baseline_selftest_disabled':
                    raise ValueError('disabled diagnostic did not refuse through its explicit gate')
                read_refusal('workspace_baseline_selftest_disabled', 403)
                report['checks']['disabled_by_default'] = True
                server.stop()
                server.start(True)
                unknown = api.request(path, {'request_id': str(uuid.uuid4()), 'command': 'unapproved'}, expected=400)
                if unknown.get('reason_code') != 'workspace_baseline_request_invalid':
                    raise ValueError('unknown diagnostic parameter was not rejected')
                read_refusal('workspace_baseline_request_invalid', 400)
                report['checks']['closed_request'] = True
                for event_type in RESERVED:
                    refusal = api.request(f'/api/company/tasks/{task}/execution-events', {
                        'event_type': event_type, 'actor': 'owner', 'payload': {},
                    }, expected=403)
                    if refusal.get('error') != 'host_only_execution_event':
                        raise ValueError('reserved event append did not refuse at host boundary')
                    read_refusal('host_only_execution_event', 403)
                save_report(evidence / 'refusal-receipts.json', redact(refusal_captures, hidden))
                report['refusal_receipt_ids'] = sorted(receipt_ids)
                report['checks']['all_reserved_appends_refused'] = True
                baseline = collect(origin, company, bearer, owner, binary, evidence / 'baseline',
                                   source_root, task_id=task)
                report['checks']['canonical_baseline'] = baseline['status'] == 'baseline_proven'
                report['baseline_report'] = str(evidence / 'baseline/baseline.json')
                report['identity'] = baseline['identity']
                if baseline['failed_checks']:
                    report['baseline_failed_checks'] = baseline['failed_checks']
                    raise ValueError('canonical baseline did not pass')
            finally:
                server.stop()
            report['cleanup'] = 'passed'
            report['passed'] = all(report['checks'].values()) and len(report['checks']) == 4
    except (OSError, ValueError, RuntimeError, urllib.error.URLError) as error:
        report['passed'] = False
        report['error'] = redact(str(error), hidden)
    except KeyboardInterrupt:
        report['passed'] = False
        report['error'] = 'private integration interrupted'
        raise
    finally:
        if server is not None:
            report['server_cleanup'] = server.outcomes
            save_report(evidence / 'server-log.json', {'log': redact(server.log.decode(errors='replace'), hidden)})
        save_report(evidence / 'integration.json', report)
    return report, evidence


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', required=True, type=Path)
    parser.add_argument('--source-root', type=Path, default=Path.cwd())
    parser.add_argument('--evidence-dir', type=Path,
                        default=os.environ.get('HSM_MACOS_PACKAGE0_EVIDENCE_DIR'))
    args = parser.parse_args()
    if args.evidence_dir is None:
        parser.error('--evidence-dir or HSM_MACOS_PACKAGE0_EVIDENCE_DIR is required')
    def interrupt(_signum, _frame):
        raise KeyboardInterrupt
    signal.signal(signal.SIGTERM, interrupt)
    try:
        report, evidence = run(args.binary, args.evidence_dir, args.source_root)
    except (OSError, ValueError, KeyboardInterrupt) as error:
        print(json.dumps({'passed': False, 'error': type(error).__name__ + ': ' + str(error)}))
        return 1
    print(json.dumps({'passed': report['passed'], 'database_lane': report['database_lane'],
                      'evidence': str(evidence), 'error': report.get('error')}))
    return 0 if report['passed'] else 1


if __name__ == '__main__':
    raise SystemExit(main())
