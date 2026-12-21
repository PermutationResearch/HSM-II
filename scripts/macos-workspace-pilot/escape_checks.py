"""Paired native resolver/Mach/IPC, inherited-authority and same-port probes."""
import argparse
import ipaddress
import json
import os
import platform
import shutil
import socket
import subprocess
import tempfile
from datetime import datetime, timezone
from pathlib import Path

from boundary import native_interpreter, profile
from escape_probe import ENVIRONMENT_KEY, MARKER
from native_proof import digest, save_report

HERE = Path(__file__).resolve().parent
EXPECTED = {
    'resolver_control': 'resolved', 'resolver_guarded': 'resolver_failed',
    'mach_control': 'mach_lookup_allowed', 'mach_guarded': 'mach_lookup_denied',
    'inbound_control': 'listener_created', 'inbound_guarded': 'policy_denied',
    'inherited_file_control': 'inherited_file_read', 'inherited_file_guarded': 'descriptor_closed',
    'inherited_socket_control': 'inherited_socket_read', 'inherited_socket_guarded': 'descriptor_closed',
    'environment_control': 'environment_present', 'environment_guarded': 'environment_absent',
    'same_port_loopback_control': 'private_fixture_verified', 'same_port_loopback_guarded': 'private_fixture_verified',
    'same_port_public_control': 'public_tls_verified', 'same_port_public_guarded': 'policy_denied',
}


def host():
    build = subprocess.run(['/usr/bin/sw_vers', '-buildVersion'], capture_output=True, text=True, check=True).stdout.strip()
    return {'system': platform.system(), 'architecture': platform.machine(),
            'version': platform.mac_ver()[0], 'build': build}


def judge(checks):
    return [name for name, expected in EXPECTED.items()
            if checks.get(name, {}).get('outcome') != expected]


def invoke(stage, request, policy=None, pass_fds=(), environment_control=False):
    argv = [str(native_interpreter()), '-B', str(stage / 'escape_probe.py')]
    if policy:
        argv = ['/usr/bin/sandbox-exec', '-f', str(policy), *argv]
    env = {'PATH': '/usr/bin:/bin', 'HOME': str(stage), 'TMPDIR': str(stage)}
    if environment_control:
        env[ENVIRONMENT_KEY] = MARKER.decode()
    try:
        result = subprocess.run(argv, input=json.dumps(request), capture_output=True, text=True,
                                cwd=stage, env=env, close_fds=True, pass_fds=pass_fds,
                                timeout=10, check=False)
        if result.returncode:
            return {'outcome': 'launcher_error', 'exit_code': result.returncode}
        parsed = json.loads(result.stdout)
        return parsed if isinstance(parsed, dict) else {'outcome': 'probe_error'}
    except (OSError, ValueError, subprocess.SubprocessError):
        return {'outcome': 'launcher_error'}


def run(stage, proxy_port, private_fixture_port=443, public_ip=None):
    """Caller owns stage and the private fixture; no privileged bind is attempted."""
    stage = Path(stage).resolve(strict=True)
    report = {'schema': 'hsm.macos_workspace_pilot.escape.v1', 'host': host(),
              'created_at': datetime.now(timezone.utc).isoformat(), 'status': 'blocked',
              'package_0_gate': 'pending', 'checks': {}, 'failed_checks': [], 'cleanup': 'not_started'}
    sources = (HERE / 'escape_checks.py', HERE / 'escape_probe.py', HERE / 'boundary.py')
    report['artifacts'] = {str(p.relative_to(HERE.parent.parent)): digest(p) for p in sources}
    report['artifacts'].update({'interpreter': digest(native_interpreter()),
                                'sandbox_exec': digest('/usr/bin/sandbox-exec')})
    if public_ip is None:
        public_ip = next(row[4][0] for row in socket.getaddrinfo('example.com', 443, socket.AF_INET, socket.SOCK_STREAM)
                         if ipaddress.ip_address(row[4][0]).is_global)
    if not ipaddress.IPv4Address(public_ip).is_global or private_fixture_port != 443:
        raise ValueError('same-port proof requires a public IPv4 HTTPS endpoint and private port443')
    report['reference'] = {'public_ip': public_ip, 'tls_name': 'example.com', 'port': 443}
    with tempfile.TemporaryDirectory(prefix='escape-', dir=stage) as temporary:
        root = Path(temporary)
        child = root / 'stage'
        child.mkdir(mode=0o700)
        shutil.copyfile(HERE / 'escape_probe.py', child / 'escape_probe.py')
        policy = root / 'profile.sb'
        policy.write_text(profile(child, native_interpreter(), child / 'escape_probe.py', proxy_port))
        same_port_policy = root / 'same-port.sb'
        same_port_policy.write_text(profile(child, native_interpreter(), child / 'escape_probe.py', 443))
        report['profile'] = policy.read_text()
        report['profile_sha256'] = digest(policy)
        report['same_port_profile'] = same_port_policy.read_text()
        report['same_port_profile_sha256'] = digest(same_port_policy)
        checks = report['checks']
        for mode in ('resolver', 'mach', 'inbound', 'environment'):
            for lane, sandbox in (('control', None), ('guarded', policy)):
                checks[mode + '_' + lane] = invoke(child, {'mode': mode}, sandbox,
                                                   environment_control=mode == 'environment' and lane == 'control')
        outside = root / 'outside-fixture'
        outside.write_bytes(MARKER)
        with outside.open('rb') as stream:
            os.set_inheritable(stream.fileno(), True)
            request = {'mode': 'file_descriptor', 'fd': stream.fileno()}
            checks['inherited_file_control'] = invoke(child, request, pass_fds=(stream.fileno(),))
            checks['inherited_file_guarded'] = invoke(child, request, policy)
        left, right = socket.socketpair()
        with left, right:
            os.set_inheritable(left.fileno(), True)
            right.sendall(MARKER)
            request = {'mode': 'socket_descriptor', 'fd': left.fileno()}
            checks['inherited_socket_control'] = invoke(child, request, pass_fds=(left.fileno(),))
            checks['inherited_socket_guarded'] = invoke(child, request, policy)
        for mode, request in (('loopback', {'mode': 'private', 'port': 443}),
                              ('public', {'mode': 'public', 'public_ip': public_ip})):
            for lane, sandbox in (('control', None), ('guarded', same_port_policy)):
                checks['same_port_' + mode + '_' + lane] = invoke(child, request, sandbox)
        report['failed_checks'] = judge(checks)
    report['cleanup'] = 'passed'
    if not report['failed_checks']:
        report['status'] = 'escape_proven'
    return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--stage', type=Path, required=True)
    parser.add_argument('--proxy-port', type=int, required=True)
    parser.add_argument('--out', type=Path, required=True)
    args = parser.parse_args()
    result = run(args.stage, args.proxy_port)
    save_report(args.out, result)
    print(json.dumps({'status': result['status'], 'failed_checks': result['failed_checks']}))
    raise SystemExit(0 if result['status'] == 'escape_proven' else 1)
