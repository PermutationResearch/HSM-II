#!/usr/bin/env python3
"""Fixed native controller cancellation and separate-session auth-helper proof."""
import argparse
import contextlib
import ctypes
import json
import os
import platform
import signal
import socket
import subprocess
import tempfile
import time
from pathlib import Path

from boundary import native_interpreter
from native_proof import digest, save_report

HERE = Path(__file__).resolve().parent
CHILD = '''import json,os,sys,time,uuid
from pathlib import Path
from lifecycle import Session
from owned_observer import OwnedObserver
from owned_observer_proof import connect_request
root=Path(sys.argv[1]);scope={key:str(uuid.uuid4()) for key in ('company_id','workspace_id','host_id')}
observer=OwnedObserver(root/'journal',scope)
session=Session(root/'session',observer=observer,controller_owned_group=True)
prepared=session.prepare(runtime_fixture=True);session.start()
if connect_request(session,credential='invalid:fixed-fixture') != 407:raise RuntimeError('fixed auth helper control failed')
(root/'pids.json').write_text(json.dumps({'controller':os.getpid(),'proxy':session.proxy.pid,'workspace':session.workload.pid,'port':session.port,'auth_sha256':prepared['digests']['auth_sha256']}))
while not (root/'close').exists():time.sleep(.02)
session.close()
'''
AUTH_EOF = ("for line in sys.stdin:\n"
            " parts=[urllib.parse.unquote(p) for p in line.strip().split()]\n"
            " print('OK' if ':'.join(parts)==expected else 'ERR',flush=True)\n")


def running_recorded(pids):
    result = subprocess.run(['/bin/ps', '-p', ','.join(map(str, pids)), '-o', 'pid=,stat='],
                            capture_output=True, text=True, timeout=3)
    if result.returncode not in (0, 1):
        raise RuntimeError('recorded member metadata unavailable')
    return [int(values[0]) for line in result.stdout.splitlines() if len(values := line.split()) == 2
            and not values[1].startswith('Z')]


def running_members(group):
    probe = subprocess.run(['/usr/bin/pgrep', '-g', str(group)], capture_output=True, text=True, timeout=3)
    if probe.returncode == 1:
        return []
    if probe.returncode != 0 or any(not value.isdecimal() for value in probe.stdout.split()):
        raise RuntimeError('owned group inventory failed')
    return running_recorded([int(value) for value in probe.stdout.split()]) if probe.stdout.split() else []


def owned_descendants(controller):
    """Only the known controller's descendants; no argv or image paths recorded."""
    library = ctypes.CDLL('/usr/lib/libproc.dylib', use_errno=True)
    library.proc_pidpath.argtypes = [ctypes.c_int, ctypes.c_void_p, ctypes.c_uint32]
    library.proc_pidpath.restype = ctypes.c_int
    expected_image = digest(native_interpreter())
    todo, seen, rows = [controller], set(), []
    while todo:
        parent = todo.pop()
        if parent in seen:
            continue
        seen.add(parent)
        if len(seen) > 32:
            raise RuntimeError('fixed descendant inventory exceeded bound')
        query = subprocess.run(['/usr/bin/pgrep', '-P', str(parent)], capture_output=True, text=True, timeout=3)
        if query.returncode not in (0, 1):
            raise RuntimeError('owned descendant inventory failed')
        for value in query.stdout.split():
            if not value.isdecimal():
                raise RuntimeError('owned descendant identity invalid')
            pid = int(value)
            todo.append(pid)
            buffer = ctypes.create_string_buffer(4096)
            count = library.proc_pidpath(pid, buffer, len(buffer))
            matches = False
            if count > 0:
                try:
                    matches = digest(Path(os.fsdecode(buffer.value))) == expected_image
                except OSError:
                    pass
            try:
                group, session = os.getpgid(pid), os.getsid(pid)
            except ProcessLookupError:
                continue
            rows.append({'pid': pid, 'parent_pid': parent, 'pgid': group, 'sid': session,
                         'matches_pinned_python_image': matches})
    return rows


def run_case(root, mode):
    root.mkdir(mode=0o700)
    source = 'import sys;sys.path.insert(0,' + repr(str(HERE)) + ')\n' + CHILD
    process = subprocess.Popen([str(native_interpreter()), '-B', '-c', source, str(root)],
        stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
        env={'PATH': '/usr/bin:/bin'}, start_new_session=True, close_fds=True)
    report = {'mode': mode, 'cleanup': 'pending'}
    recorded = [process.pid]
    try:
        report['dedicated_group'] = os.getpgid(process.pid) == process.pid
        if not report['dedicated_group']:
            raise RuntimeError('controller did not own its group')
        deadline = time.monotonic() + 10
        while not (root / 'pids.json').exists() and time.monotonic() < deadline:
            time.sleep(0.02)
        if not (root / 'pids.json').exists():
            raise RuntimeError('owned fixed leaders did not become ready')
        pids = json.loads((root / 'pids.json').read_text())
        report['observed_pids'] = {name: pids[name] for name in ('controller', 'proxy', 'workspace')}
        report['leaders_share_owned_group'] = (pids['controller'] == process.pid
            and os.getpgid(pids['proxy']) == process.pid and os.getpgid(pids['workspace']) == process.pid)
        environment = json.loads((root / 'session/stage/environment.json').read_text())
        report['actual_child_environment_and_devnull'] = environment == {
            'schema': 'company_os.macos_fixed_environment.v1', 'clean': True,
            'stdin_eof': True, 'stdin_is_null': True}
        descendants = owned_descendants(process.pid)
        report['owned_descendants'] = descendants
        recorded += [row['pid'] for row in descendants]
        helpers = [row for row in descendants if row['parent_pid'] == pids['proxy']
                   and row['matches_pinned_python_image']]
        report['auth_helpers'] = helpers
        report['actual_auth_helper_identity'] = bool(helpers)
        auth = root / 'session/auth.py'
        report['auth_source_sha256'] = digest(auth)
        report['fixed_auth_source_reads_stdin_to_eof'] = (
            digest(auth) == pids['auth_sha256'] and auth.read_text().endswith(AUTH_EOF))
        start = time.monotonic()
        if mode == 'normal_close':
            (root / 'close').touch()
        else:
            os.killpg(process.pid, signal.SIGKILL)
        process.wait(timeout=10)
        while (running_members(process.pid) or running_recorded(recorded)) and time.monotonic() - start < 10:
            time.sleep(0.01)
        report['controller_exit'] = process.returncode
        report['remaining_recorded_pids'] = running_recorded(recorded)
        report['remaining_group_pids'] = running_members(process.pid)
        try:
            stream = socket.create_connection(('127.0.0.1', pids['port']), timeout=1)
        except ConnectionRefusedError:
            report['owned_listener_closed'] = True
        else:
            stream.close()
            report['owned_listener_closed'] = False
        report['elapsed_ms'] = (time.monotonic() - start) * 1000
        report['retired_all_within_bound'] = (
            report['controller_exit'] == (0 if mode == 'normal_close' else -signal.SIGKILL)
            and not report['remaining_recorded_pids'] and not report['remaining_group_pids']
            and report['owned_listener_closed'] and report['elapsed_ms'] < 10000)
    finally:
        if running_members(process.pid):
            with contextlib.suppress(ProcessLookupError):
                os.killpg(process.pid, signal.SIGKILL)
        process.wait(timeout=3)
        process.stderr.close()
        report['cleanup'] = 'passed' if not running_members(process.pid) and not running_recorded(recorded) else 'failed'
    return report


def run_fixed_group_proof(root):
    cases = [run_case(Path(root) / name, name) for name in ('normal_close', 'forced_group_kill')]
    checks = {
        'dedicated_group': all(case['dedicated_group'] for case in cases),
        'leaders_share_owned_group': all(case['leaders_share_owned_group'] for case in cases),
        'actual_child_environment_and_devnull': all(case['actual_child_environment_and_devnull'] for case in cases),
        'actual_auth_helper_identity': all(case['actual_auth_helper_identity'] for case in cases),
        'normal_close_retired_all': cases[0]['retired_all_within_bound'],
        'forced_group_kill_retired_all': cases[1]['retired_all_within_bound'],
        'fixed_helper_eof_lifetime': all(case['fixed_auth_source_reads_stdin_to_eof']
                                         and case['actual_auth_helper_identity']
                                         and case['retired_all_within_bound'] for case in cases),
    }
    return {'schema': 'company_os.macos_fixed_controller_group_proof.v1',
            'passed': all(checks.values()), 'runtimeIntegration': 'blocked', 'activationAvailable': False,
            'cleanup': 'passed' if all(case['cleanup'] == 'passed' for case in cases) else 'failed',
            'checks': checks, 'cases': cases,
            'limitation': 'Squid auth helper may own a separate session; its fixed stdin-EOF lifetime is measured, not inferred from controller group membership.'}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--out', required=True, type=Path)
    args = parser.parse_args()
    if args.out.exists():
        parser.error('output already exists')
    report = {'schema': 'company_os.macos_fixed_controller_group_proof.v1', 'passed': False,
              'runtimeIntegration': 'blocked', 'activationAvailable': False}
    try:
        if platform.system() != 'Darwin':
            raise RuntimeError('native Mac required')
        with tempfile.TemporaryDirectory(prefix='hsm-runtime-group-', dir='/private/tmp') as temporary:
            Path(temporary).chmod(0o700)
            report.update(run_fixed_group_proof(Path(temporary)))
        report['artifacts'] = {name: digest(HERE / name) for name in (
            'runtime_group_proof.py', 'lifecycle.py', 'owned_observer.py', 'boundary.py', 'proxy_policy.py', 'proxy_proof.py')}
        report['artifacts']['interpreter'] = digest(native_interpreter())
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        report['error'] = type(error).__name__
    save_report(args.out, report)
    print(json.dumps({'passed': report['passed'], 'runtimeIntegration': 'blocked', 'activationAvailable': False}))
    return 0 if report['passed'] and report.get('cleanup') == 'passed' else 1


if __name__ == '__main__':
    raise SystemExit(main())
