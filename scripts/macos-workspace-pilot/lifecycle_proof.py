#!/usr/bin/env python3
"""Local-only Mac revocation/restart/proxy-loss proof. No runtime integration."""
import argparse
import contextlib
import json
import os
import platform
import signal
import subprocess
import tempfile
import time
from datetime import datetime, timezone
from pathlib import Path

from boundary import native_interpreter
from lifecycle import Session, group_alive
from lifecycle_client import await_closed, heartbeat, open_tunnel
from native_proof import digest, save_report

HERE = Path(__file__).resolve().parent
CHECKS = ('revoked_active_tunnel_closed', 'revoked_workload_joined',
          'revoked_new_connection_denied', 'old_token_rejected_after_restart',
          'fresh_token_works_after_restart', 'prior_generation_cannot_readmit',
          'loss_active_tunnel_closed', 'loss_workload_joined', 'loss_workload_force_killed',
          'loss_session_retired', 'clean_groups')


def judge(report):
    checks = report.get('checks', {})
    failed = [name for name in CHECKS if checks.get(name) is not True]
    for name in ('revocation_ms', 'loss_ms'):
        elapsed = report.get(name)
        if not isinstance(elapsed, (int, float)) or isinstance(elapsed, bool) or not 0 <= elapsed < 10000:
            failed.append(name)
    if report.get('controls') != {'before_revoke_keepalive': True, 'before_loss_keepalive': True}:
        failed.append('matched_keepalive_controls')
    return failed


def run(report):
    report['artifacts'] = {f'scripts/macos-workspace-pilot/{name}': digest(HERE / name)
                           for name in ('lifecycle.py', 'lifecycle_proof.py', 'lifecycle_client.py', 'boundary.py',
                                        'proxy_proof.py', 'native_proof.py')}
    report['artifacts'].update({'interpreter': digest(native_interpreter()),
                                'squid': digest('/opt/homebrew/opt/squid/sbin/squid'),
                                'sandbox_exec': digest('/usr/bin/sandbox-exec')})
    sessions, tunnels = [], []
    try:
        with contextlib.ExitStack() as stack:
            temporary = stack.enter_context(tempfile.TemporaryDirectory(prefix='hsm-mac-lifecycle-', dir='/private/tmp'))
            root = Path(temporary)
            first = Session(root / 'first')
            stack.callback(first.close)
            sessions.append(first)
            first.start()
            report['config'] = first.config.read_text()
            report['config_sha256'] = digest(first.config)
            tunnel, status = open_tunnel(first.port, first.credential)
            if status != 200:
                raise RuntimeError('positive tunnel control did not establish')
            tunnels.append(tunnel)
            report['controls']['before_revoke_keepalive'] = heartbeat(tunnel) and heartbeat(tunnel)
            if not report['controls']['before_revoke_keepalive']:
                raise RuntimeError('reference is not a live persistent tunnel')
            old_credential, port = first.credential, first.port
            start = time.monotonic()
            first.revoke()
            report['checks']['revoked_active_tunnel_closed'] = await_closed(tunnel)
            report['revocation_ms'] = (time.monotonic() - start) * 1000
            report['checks']['revoked_workload_joined'] = first.workload.poll() is not None and not group_alive(first.workload.pid)
            try:
                leftover, _ = open_tunnel(port, old_credential)
                if leftover:
                    leftover.close()
                report['checks']['revoked_new_connection_denied'] = False
            except ConnectionRefusedError:
                # Listener gone after explicit teardown; not a general network denial.
                report['checks']['revoked_new_connection_denied'] = True
            try:
                first.start()
                report['checks']['prior_generation_cannot_readmit'] = False
            except RuntimeError:
                report['checks']['prior_generation_cannot_readmit'] = first.terminal.is_set()
            second = Session(root / 'second', port=port)
            stack.callback(second.close)
            sessions.append(second)
            second.start(stubborn=True)
            refused, status = open_tunnel(port, old_credential)
            if refused:
                refused.close()
            report['checks']['old_token_rejected_after_restart'] = status == 407
            fresh, status = open_tunnel(port, second.credential)
            if fresh:
                tunnels.append(fresh)
            report['checks']['fresh_token_works_after_restart'] = status == 200 and heartbeat(fresh)
            report['controls']['before_loss_keepalive'] = bool(fresh) and heartbeat(fresh)
            start = time.monotonic()
            os.kill(second.proxy.pid, signal.SIGKILL)  # Kill only this owned Squid leader.
            if not second.terminal.wait(8):
                raise RuntimeError('proxy-loss supervisor did not settle')
            second.close()
            report['checks']['loss_active_tunnel_closed'] = await_closed(fresh) if fresh else False
            report['loss_ms'] = (time.monotonic() - start) * 1000
            report['checks']['loss_workload_joined'] = second.workload.poll() is not None and not group_alive(second.workload.pid)
            report['checks']['loss_workload_force_killed'] = second.workload.returncode == -signal.SIGKILL
            report['checks']['loss_session_retired'] = second.terminal.is_set() and not second.secret.exists()
            report['checks']['clean_groups'] = all(not group_alive(s.proxy.pid) and not group_alive(s.workload.pid) for s in sessions)
            report['generations'] = [s.generation for s in sessions]
    finally:
        for tunnel in tunnels:
            tunnel.close()
        for session in reversed(sessions):
            session.close()
        report['cleanup'] = 'passed'
    report['failed_checks'] = judge(report)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--out', required=True, type=Path)
    args = parser.parse_args()
    if args.out.exists():
        parser.error('output already exists')
    report = {'schema': 'hsm.macos_workspace_pilot.lifecycle.v1',
              'created_at': datetime.now(timezone.utc).isoformat(),
              'host': {'system': platform.system(), 'architecture': platform.machine(), 'version': platform.mac_ver()[0],
                       'build': subprocess.run(['/usr/bin/sw_vers', '-buildVersion'], capture_output=True, text=True, check=True).stdout.strip()},
              'status': 'blocked', 'package_0_gate': 'pending', 'cleanup': 'not_started',
              'checks': {}, 'controls': {}, 'failed_checks': [],
              'limitations': ['Disposable feasibility supervisor only; no runtime or grant integration',
                              'No Company OS server receipts or admission/capacity authority']}
    try:
        if platform.system() != 'Darwin' or platform.machine() != 'arm64':
            raise RuntimeError('native arm64 Mac required')
        run(report)
        if not report['failed_checks']:
            report['status'] = 'lifecycle_proven'
    except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as error:
        report['failed_checks'].append(type(error).__name__)
        report['error'] = str(error) if isinstance(error, RuntimeError) else type(error).__name__
    save_report(args.out, report)
    print(json.dumps({'status': report['status'], 'failed_checks': report['failed_checks'], 'report': str(args.out)}))
    return 0 if report['status'] == 'lifecycle_proven' else 1


if __name__ == '__main__':
    raise SystemExit(main())
