#!/usr/bin/env python3
"""Collect and verify real receipts from the fixed operator-only Mac self-test.

This client cannot select execution code, paths, environment, network access or
backend. It sends only a request UUID to the authenticated diagnostic endpoint.
All persisted observations below come from server responses, not client labels.
"""
import argparse
import ipaddress
import json
import re
import stat
import urllib.error
import urllib.parse
import urllib.request
import uuid
from datetime import datetime, timezone
from pathlib import Path

from boundary import native_interpreter
from escape_checks import host
from native_proof import digest, save_report

HERE = Path(__file__).resolve().parent
SCHEMA = 'hsm.company_os.workspace_baseline_selftest.v1'
BACKEND = 'hsm_operator_workspace_baseline_v1'
KIND = 'macos_seatbelt_fixed_fixture_v1'
TOOL = 'company_workspace_baseline_selftest'
RECEIPT_SCHEMA = 'hsm.company_os.workspace_baseline_receipt.v1'
FIXTURE_SHA256 = 'sha256:24d2c77cf3ea9727f634dfae9c4fff511aad8038c68b8588598b48e99f43d9f8'
SCOPE_KEYS = ('company_id', 'task_id', 'run_id', 'dispatch_generation', 'call_id')
CAPTURE_KINDS = ('selftest', 'task', 'run', 'task_events', 'run_story')
DIGEST = re.compile(r'sha256:[0-9a-f]{64}\Z')
RECEIPT_KEYS = frozenset((
    'schema', 'diagnostic_kind', *SCOPE_KEYS, 'fixture_sha256', 'profile_sha256',
    'executable_sha256', 'source_tree_before_sha256', 'source_tree_after_sha256',
    'staged_output_sha256', 'expected_output_sha256', 'publication_errno',
    'exit_code', 'cleanup', 'network',
))
RUST_SOURCES = (
    'src/company_os/workspace_baseline/mod.rs', 'src/company_os/workspace_baseline/http.rs',
    'src/company_os/workspace_baseline/store.rs', 'src/harness/macos_workspace_baseline.rs',
    'src/tools/workspace_baseline.rs', 'src/tools/registry.rs', 'src/runtime_control.rs',
    'crates/company-os-core/src/workspace_security/baseline_receipt.rs',
    'crates/hsm-api-contract/src/worker_events.rs',
    'crates/company-os-api/src/worker_events.rs',
)


def valid_uuid(value):
    if not isinstance(value, str):
        return False
    try:
        parsed = uuid.UUID(value)
        return parsed.int != 0 and str(parsed) == value
    except ValueError:
        return False


def object_or_empty(value):
    return value if isinstance(value, dict) else {}


def receipt_errors(receipt, scope, fixture_sha256, interpreter_sha256):
    """Mirror the closed Rust wire contract, without claiming client authority."""
    errors = []
    receipt = object_or_empty(receipt)
    if set(receipt) != RECEIPT_KEYS:
        errors.append('receipt_shape')
    if receipt.get('schema') != RECEIPT_SCHEMA or receipt.get('diagnostic_kind') != KIND:
        errors.append('receipt_schema')
    if any(not valid_uuid(scope.get(key)) or receipt.get(key) != scope.get(key) for key in SCOPE_KEYS):
        errors.append('receipt_scope')
    for key in RECEIPT_KEYS:
        if key.endswith('_sha256') and not isinstance(receipt.get(key), str):
            errors.append('receipt_digest')
            break
        if key.endswith('_sha256') and not DIGEST.fullmatch(receipt[key]):
            errors.append('receipt_digest')
            break
    if fixture_sha256 != FIXTURE_SHA256 or receipt.get('fixture_sha256') != fixture_sha256:
        errors.append('fixture_pin')
    if receipt.get('executable_sha256') != interpreter_sha256:
        errors.append('interpreter_pin')
    if (not receipt.get('source_tree_before_sha256') or
            receipt.get('source_tree_before_sha256') != receipt.get('source_tree_after_sha256')):
        errors.append('original_changed')
    if (not receipt.get('staged_output_sha256') or
            receipt.get('staged_output_sha256') != receipt.get('expected_output_sha256')):
        errors.append('staged_output')
    if type(receipt.get('publication_errno')) is not int or receipt['publication_errno'] not in (1, 13):
        errors.append('publication_not_denied')
    if type(receipt.get('exit_code')) is not int or receipt['exit_code'] != 0:
        errors.append('fixture_exit')
    if receipt.get('cleanup') != 'confirmed' or receipt.get('network') != 'denied':
        errors.append('boundary_unconfirmed')
    return errors


def validate_captures(captures, scope, runtime_sha256, interpreter_sha256,
                      fixture_sha256=FIXTURE_SHA256):
    """Require exact observed server identities, reserved ledgers and terminality."""
    failures = []

    def fail(code):
        if code not in failures:
            failures.append(code)

    if any(not valid_uuid(scope.get(key)) for key in SCOPE_KEYS):
        fail('scope_invalid')
    if not isinstance(runtime_sha256, str) or not DIGEST.fullmatch(runtime_sha256):
        fail('runtime_pin_invalid')
    rows = {key: object_or_empty(captures.get(key)) for key in CAPTURE_KINDS}
    for key in CAPTURE_KINDS:
        if not rows[key]:
            fail(key + '_capture_missing')
    response = rows['selftest']
    if (response.get('schema') != SCHEMA or response.get('backend') != BACKEND or
            response.get('diagnostic_kind') != KIND or response.get('ok') is not True or
            response.get('status') != 'success' or response.get('general_runtime_enabled') is not False):
        fail('selftest_not_proven')
    if any(response.get(key) != scope.get(key) for key in SCOPE_KEYS):
        fail('selftest_scope_mismatch')
    if response.get('runtime_artifact_sha256') != runtime_sha256:
        fail('server_runtime_mismatch')
    receipt = object_or_empty(response.get('workspace_baseline'))
    for error in receipt_errors(receipt, scope, fixture_sha256, interpreter_sha256):
        fail(error)
    task = object_or_empty(rows['task'].get('task'))
    if task.get('id') != scope.get('task_id') or task.get('company_id') != scope.get('company_id'):
        fail('task_scope_mismatch')
    run = object_or_empty(rows['run'].get('run'))
    meta = object_or_empty(run.get('meta'))
    if (run.get('id') != scope.get('run_id') or run.get('task_id') != scope.get('task_id') or
            run.get('company_id') != scope.get('company_id') or run.get('external_system') != 'hsm' or
            run.get('status') != 'success' or not run.get('finished_at')):
        fail('run_not_terminal')
    if (meta.get('execution_backend') != BACKEND or meta.get('diagnostic_kind') != KIND or
            meta.get('dispatch_generation') != scope.get('dispatch_generation') or
            meta.get('call_id') != scope.get('call_id') or meta.get('general_runtime_enabled') is not False or
            meta.get('runtime_artifact_sha256') != runtime_sha256 or meta.get('workspace_baseline') != receipt):
        fail('run_receipt_mismatch')
    events = rows['task_events']
    if events.get('task_id') != scope.get('task_id'):
        fail('task_events_scope_mismatch')
    event_rows = events.get('events')
    owned = {}
    for event in event_rows if isinstance(event_rows, list) else []:
        event = object_or_empty(event)
        payload = object_or_empty(event.get('payload'))
        if payload.get('run_id') != scope.get('run_id'):
            continue
        kind = event.get('event_type')
        if kind not in ('workspace_baseline_admitted', 'workspace_baseline_tool_start',
                        'workspace_baseline_tool_complete', 'workspace_baseline_terminal'):
            continue
        if kind in owned:
            fail('duplicate_reserved_receipt')
        owned[kind] = event
        if (not valid_uuid(event.get('id')) or type(event.get('seq')) is not int or event['seq'] < 1 or
                any(payload.get(key) != scope.get(key) for key in SCOPE_KEYS) or
                payload.get('runtime_artifact_sha256') != runtime_sha256):
            fail('reserved_receipt_identity')
    expected_kinds = ('workspace_baseline_admitted', 'workspace_baseline_tool_start',
                      'workspace_baseline_tool_complete', 'workspace_baseline_terminal')
    if any(key not in owned for key in expected_kinds):
        fail('reserved_receipts_missing')
    else:
        sequence = [owned[key].get('seq') for key in expected_kinds]
        if any(type(seq) is not int for seq in sequence) or sequence != sorted(set(sequence)):
            fail('receipt_order')
    for suffix in ('start', 'complete'):
        payload = object_or_empty(owned.get('workspace_baseline_tool_' + suffix, {}).get('payload'))
        if (payload.get('event_type') != 'tool_' + suffix or payload.get('tool_name') != TOOL or
                payload.get('company_id') != scope.get('company_id') or payload.get('success') is not True or
                payload.get('execution_backend') != BACKEND or
                payload.get('task_key') != f"workspace-baseline:{scope.get('run_id')}:{scope.get('dispatch_generation')}"):
            fail('actual_tool_' + suffix + '_missing')
    complete = object_or_empty(owned.get('workspace_baseline_tool_complete', {}).get('payload'))
    if complete.get('workspace_baseline') != receipt:
        fail('canonical_staging_receipt_mismatch')
    admitted = object_or_empty(owned.get('workspace_baseline_admitted', {}).get('payload'))
    governance = object_or_empty(admitted.get('governance'))
    if (admitted.get('backend') != BACKEND or admitted.get('diagnostic_kind') != KIND or
            admitted.get('general_runtime_enabled') is not False or
            governance.get('auth_mode') != 'principal_token' or
            not valid_uuid(governance.get('principal_token_id')) or not governance.get('authenticated_principal')):
        fail('owner_admission_not_proven')
    terminal = object_or_empty(owned.get('workspace_baseline_terminal', {}).get('payload'))
    if (terminal.get('status') != 'success' or terminal.get('success') is not True or
            terminal.get('backend') != BACKEND or terminal.get('general_runtime_enabled') is not False):
        fail('terminal_receipt_missing')
    story = rows['run_story']
    story_scope, story_run = object_or_empty(story.get('scope')), object_or_empty(story.get('run'))
    if (story.get('schema') != 'hsm.company_os.run_story.v1' or
            story_scope.get('company_id') != scope.get('company_id') or story_scope.get('run_id') != scope.get('run_id') or
            story_run.get('id') != scope.get('run_id') or story_run.get('task_id') != scope.get('task_id') or
            story_run.get('terminal') is not True or story_run.get('status') != 'success' or
            story_run.get('settlement_pending') is not False or not isinstance(story.get('receipts'), dict)):
        fail('run_story_not_proven')
    return failures


def validate_origin(value):
    parsed = urllib.parse.urlsplit(value)
    try:
        allowed = ipaddress.ip_address(parsed.hostname or '').is_loopback
        port = parsed.port
    except ValueError:
        allowed, port = False, None
    if (parsed.scheme != 'http' or not allowed or not port or parsed.username or parsed.password or
            parsed.path not in ('', '/') or parsed.query or parsed.fragment):
        raise ValueError('an explicit numeric-loopback HTTP origin and port are required')
    return value.rstrip('/')


def read_credential(path):
    path = Path(path)
    metadata = path.stat()
    if path.is_symlink() or not stat.S_ISREG(metadata.st_mode) or stat.S_IMODE(metadata.st_mode) & 0o077:
        raise ValueError('credential must be a private regular file')
    value = path.read_text().strip()
    if len(value) < 32 or any(ord(char) < 32 for char in value):
        raise ValueError('credential material is missing or invalid')
    return value


def redact(value, secrets):
    if isinstance(value, dict):
        return {key: '[REDACTED]' if key.lower() in {
            'principal_token', 'access_token', 'refresh_token', 'api_key', 'authorization', 'password', 'secret'
        } else redact(item, secrets) for key, item in value.items()}
    if isinstance(value, list):
        return [redact(item, secrets) for item in value]
    if isinstance(value, str):
        for secret in secrets:
            value = value.replace(secret, '[REDACTED]')
    return value


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise ValueError('baseline API redirects are refused')


def collect(origin, company_id, bearer, principal, runtime_path, output_dir,
            source_root, task_id=None, request_id=None):
    """Run one fixed self-test and capture actual scoped server responses."""
    origin = validate_origin(origin)
    if not valid_uuid(company_id) or (task_id is not None and not valid_uuid(task_id)):
        raise ValueError('invalid company/task scope')
    request_id = request_id or str(uuid.uuid4())
    if not valid_uuid(request_id):
        raise ValueError('invalid self-test request identity')
    output_dir = Path(output_dir)
    output_dir.mkdir(mode=0o700, parents=False, exist_ok=False)
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}), NoRedirect())
    headers = {'Authorization': 'Bearer ' + bearer, 'x-hsm-principal-token': principal,
               'x-hsm-principal-company-id': company_id, 'Content-Type': 'application/json'}
    captures = {}
    report = {'schema': 'hsm.macos_workspace_pilot.baseline.v1', 'source': 'company_os_server',
              'backend': BACKEND, 'host': host(), 'created_at': datetime.now(timezone.utc).isoformat(),
              'status': 'blocked', 'package_0_gate': 'pending', 'failed_checks': [], 'cleanup': 'not_started',
              'identity': {'company_id': company_id}, 'capture_files': {}}
    runtime_hash, interpreter_hash = digest(runtime_path), digest(native_interpreter())
    report['artifacts'] = {'runtime': runtime_hash, 'interpreter': interpreter_hash,
                           'sandbox_exec': digest('/usr/bin/sandbox-exec')}
    for name in ('server_baseline.py', 'boundary.py', 'escape_checks.py', 'native_proof.py'):
        report['artifacts']['scripts/macos-workspace-pilot/' + name] = digest(HERE / name)
    for name in RUST_SOURCES:
        report['artifacts'][name] = digest(Path(source_root) / name)

    def call(path, body=None, timeout=20):
        request = urllib.request.Request(origin + path, headers=headers,
                                         data=json.dumps(body).encode() if body is not None else None)
        with opener.open(request, timeout=timeout) as response:
            data = response.read(4 * 1024 * 1024 + 1)
            if len(data) > 4 * 1024 * 1024:
                raise ValueError('baseline response exceeded bound')
            value = json.loads(data)
            if not isinstance(value, dict):
                raise ValueError('baseline response was not an object')
            return redact(value, (bearer, principal))

    try:
        if task_id is None:
            created = call(f'/api/company/companies/{company_id}/tasks', {
                'title': 'Fixed Mac workspace baseline self-test',
                'specification': 'Operator-approved fixed pinned Mac fixture only; general runtime stays disabled.',
                'owner_persona': 'owner', 'requires_human': False,
            })
            task_id = object_or_empty(created.get('task', created)).get('id')
            if not valid_uuid(task_id):
                raise ValueError('task creation did not return a canonical task ID')
        report['identity']['task_id'] = task_id
        captures['selftest'] = call(f'/api/company/companies/{company_id}/tasks/{task_id}/workspace-baseline-selftest',
                                     {'request_id': request_id}, timeout=30)
        scope = {key: captures['selftest'].get(key) for key in SCOPE_KEYS}
        report['identity'] = scope
        if not valid_uuid(scope.get('run_id')):
            raise ValueError('self-test did not return a canonical run ID')
        run_id = scope['run_id']
        captures['task'] = call(f'/api/company/companies/{company_id}/tasks/{task_id}')
        captures['run'] = call(f'/api/company/companies/{company_id}/agent-runs/{run_id}')
        captures['task_events'] = call(f'/api/company/tasks/{task_id}/events?limit=2000')
        captures['run_story'] = call(f'/api/company/companies/{company_id}/agent-runs/{run_id}/story')
        report['workspace_baseline'] = captures['selftest'].get('workspace_baseline')
        report['runtime_artifact_sha256'] = captures['selftest'].get('runtime_artifact_sha256')
        report['failed_checks'] = validate_captures(captures, scope, runtime_hash, interpreter_hash)
        if not report['failed_checks']:
            report['status'] = 'baseline_proven'
            report['cleanup'] = 'passed'
    except urllib.error.HTTPError as error:
        report['failed_checks'].append('server_http_' + str(error.code))
    except (OSError, ValueError, urllib.error.URLError) as error:
        report['failed_checks'].append(type(error).__name__)
    for kind, value in captures.items():
        path = output_dir / (kind + '.json')
        save_report(path, value)
        report['capture_files'][kind] = str(path)
        report['artifacts']['server_capture_' + kind] = digest(path)
    save_report(output_dir / 'baseline.json', report)
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base-url', required=True)
    parser.add_argument('--company-id', required=True)
    parser.add_argument('--task-id')
    parser.add_argument('--request-id')
    parser.add_argument('--bearer-file', required=True, type=Path)
    parser.add_argument('--principal-file', required=True, type=Path)
    parser.add_argument('--runtime-path', required=True, type=Path)
    parser.add_argument('--source-root', type=Path, default=HERE.parents[1])
    parser.add_argument('--out-dir', required=True, type=Path)
    args = parser.parse_args()
    report = collect(args.base_url, args.company_id, read_credential(args.bearer_file),
                     read_credential(args.principal_file), args.runtime_path, args.out_dir,
                     args.source_root, args.task_id, args.request_id)
    print(json.dumps({'status': report['status'], 'failed_checks': report['failed_checks'],
                      'identity': report['identity'], 'report': str(args.out_dir / 'baseline.json')}))
    return 0 if report['status'] == 'baseline_proven' else 1


if __name__ == '__main__':
    raise SystemExit(main())
