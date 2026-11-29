#!/usr/bin/env python3
"""Real owned Session/Squid metadata proof; high loopback ports, no activation."""
import argparse
import base64
import json
import platform
import socket
import subprocess
import tempfile
import time
import uuid
from pathlib import Path

from boundary import native_interpreter
from lifecycle import Session, group_alive
from host_agent import AgentError
from native_proof import digest, save_report
from observer_wire import parse_record
from owned_observer import OwnedObserver
from proxy_proof import SQUID

HERE = Path(__file__).resolve().parent


def connect_request(session, port=443, credential=None):
    """Fixed example.com request through this fixture's owned high-port proxy."""
    token = base64.b64encode((session.credential if credential is None else credential).encode()).decode()
    with socket.create_connection(('127.0.0.1', session.port), timeout=8) as stream:
        stream.settimeout(8)
        stream.sendall((f'CONNECT example.com:{port} HTTP/1.1\r\nHost: example.com:{port}\r\n'
                        f'Proxy-Authorization: Basic {token}\r\n\r\n').encode())
        data = b''
        while b'\r\n\r\n' not in data and len(data) < 16384:
            part = stream.recv(1024)
            if not part:
                break
            data += part
        return int(data.split(b' ', 2)[1])


def records(path, scope):
    return [parse_record(line, scope) for line in Path(path).read_bytes().splitlines(keepends=True)]


def run_fixture(root, scope):
    """Awaitable actual-producer seam reused by tests; owns and joins every worker."""
    journal = Path(root) / 'observer.jsonl'
    observer = OwnedObserver(journal, scope, heartbeat_seconds=0.2)
    session = None
    try:
        session = Session(Path(root) / 'session', observer=observer)
        session.start()
        statuses = [connect_request(session), connect_request(session, 80),
                    connect_request(session, credential='invalid:fixed-fixture')]
        if statuses != [200, 403, 407]:
            raise RuntimeError('owned CONNECT controls did not match expected statuses')
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            events = records(journal, scope)
            outcomes = {event['observation']['outcome'] for event in events
                        if event['observation']['kind'] == 'proxy_decision'}
            if outcomes == {'connect_completed', 'policy_denied', 'authentication_denied'}:
                break
            time.sleep(0.05)
        else:
            raise RuntimeError('real Squid completion records not observed')
        alive = records(journal, scope)
        for source in ('owned_process_lifecycle', 'explicit_proxy_decisions'):
            latest = next(event for event in reversed(alive) if event['observation']['kind'] == 'observer_status'
                          and event['observation']['source'] == source)
            if latest['observation']['state'] != 'observing' or time.time_ns() // 1_000_000 - latest['observed_at_ms'] > 15000:
                raise RuntimeError('owned source did not report fresh observing status')
        config_digest = digest(session.config)
    finally:
        if session is not None:
            session.close()
        observer.close()
    events = records(journal, scope)
    processes = [event['observation'] for event in events if event['observation']['kind'] == 'owned_process_lifecycle']
    if {(row['role'], row['phase']) for row in processes} != {
            ('proxy_leader', 'spawned'), ('proxy_leader', 'exited'),
            ('workspace_leader', 'spawned'), ('workspace_leader', 'exited')}:
        raise RuntimeError('owned leader lifecycle incomplete')
    expected = {'proxy_leader': digest(SQUID), 'workspace_leader': digest('/usr/bin/sandbox-exec')}
    if any(row['spawned_executable_sha256'] != expected[row['role']] for row in processes):
        raise RuntimeError('measured initial leader executable digest mismatch')
    for source in ('owned_process_lifecycle', 'explicit_proxy_decisions'):
        latest = next(event['observation'] for event in reversed(events)
                      if event['observation']['kind'] == 'observer_status' and event['observation']['source'] == source)
        if latest['state'] != 'stopped':
            raise RuntimeError('stopped source status missing')
    if observer.worker.is_alive() or group_alive(session.proxy.pid) or group_alive(session.workload.pid):
        raise RuntimeError('owned producer failed to join')
    if session.credential in journal.read_text() or 'invalid:fixed-fixture' in journal.read_text():
        raise RuntimeError('credential leaked into observer journal')
    return {'events': events, 'config_sha256': config_digest, 'cleanup': 'passed',
            'checks': {'actual_squid_200_403_407': True, 'leader_spawn_exit': True,
                       'fresh_owned_sources': True, 'stopped_sources': True, 'joined_workers': True,
                       'credential_free_metadata': True, 'measured_initial_executables': True}}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--out', required=True, type=Path)
    args = parser.parse_args()
    if args.out.exists():
        parser.error('output already exists')
    report = {'schema': 'company_os.macos_owned_observer_proof.v1', 'status': 'failed',
              'runtimeIntegration': 'blocked', 'activationAvailable': False}
    try:
        if platform.system() != 'Darwin':
            raise RuntimeError('native Mac required')
        report['artifacts'] = {name: digest(HERE / name) for name in (
            'owned_observer.py', 'observer_wire.py', 'lifecycle.py', 'owned_observer_proof.py')}
        report['artifacts'].update(squid=digest(SQUID), interpreter=digest(native_interpreter()),
                                   sandbox_exec=digest('/usr/bin/sandbox-exec'))
        report['squid_version'] = subprocess.run([str(SQUID), '-v'], capture_output=True,
                                                text=True, timeout=5, check=True).stdout.splitlines()[0]
        scope = {key: str(uuid.uuid4()) for key in ('company_id', 'workspace_id', 'host_id')}
        with tempfile.TemporaryDirectory(prefix='hsm-owned-observer-', dir='/private/tmp') as temporary:
            Path(temporary).chmod(0o700)
            report.update(run_fixture(Path(temporary), scope))
        report['status'] = 'proven'
    except (OSError, ValueError, RuntimeError, AgentError, subprocess.SubprocessError) as error:
        report['error'] = type(error).__name__
    save_report(args.out, report)
    print(json.dumps({'status': report['status'], 'runtimeIntegration': 'blocked', 'activationAvailable': False}))
    return 0 if report['status'] == 'proven' else 1


if __name__ == '__main__':
    raise SystemExit(main())
