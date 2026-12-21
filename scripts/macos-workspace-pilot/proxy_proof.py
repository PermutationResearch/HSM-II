#!/usr/bin/env python3
"""Real native Squid CONNECT/DNS proof, using owned loopback fixtures only."""
import argparse
import contextlib
import hashlib
import inspect
import ipaddress
import json
import os
import platform
import secrets
import shlex
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
from datetime import datetime, timezone
from pathlib import Path

from boundary import native_interpreter, profile
from native_proof import digest, save_report
from proxy_judge import judge

HERE = Path(__file__).resolve().parent
SQUID = Path('/opt/homebrew/opt/squid/sbin/squid')
FIXTURE = HERE / 'privileged_fixture.py'
DNS_FIXTURE = HERE.parent / 'linux-workspace-pilot/dns_fixture.py'


def run_verified(argv):
    """Run the fixture helper from verified bytes. argv: FIXTURE SHA256 DNS SHA256 -- ARGS.

    Its source is passed to `python -I -B -S -c`, so the code that may run as root
    reads each file once, refuses a digest mismatch before executing either, and
    never imports from or adds the checkout to sys.path.
    """
    import hashlib
    import sys
    import types
    fixture_path, fixture_sha256, dns_path, dns_sha256, separator, *rest = argv
    if separator != '--':
        raise SystemExit('verified loader: malformed arguments')
    verified = []
    for path, expected in ((fixture_path, fixture_sha256), (dns_path, dns_sha256)):
        with open(path, 'rb') as stream:
            data = stream.read()
        if hashlib.sha256(data).hexdigest() != expected:
            raise SystemExit('verified loader: digest mismatch, refusing ' + path)
        verified.append(compile(data, path, 'exec'))
    dns = types.ModuleType('dns_fixture')
    dns.__file__ = dns_path
    sys.modules['dns_fixture'] = dns
    exec(verified[1], dns.__dict__)
    main = types.ModuleType('__main__')
    main.__file__ = fixture_path
    sys.modules['__main__'] = main
    sys.argv = [fixture_path, *rest]
    exec(verified[0], main.__dict__)


# Captured when this proof starts; the elevated command carries this text, not a path.
LOADER = 'import sys\n' + inspect.getsource(run_verified) + 'run_verified(sys.argv[1:])\n'


def helper_digests(fixture=FIXTURE, dns=DNS_FIXTURE):
    """Read each helper source once; the loader accepts only these SHA-256 digests."""
    return tuple((Path(path), hashlib.sha256(Path(path).read_bytes()).hexdigest()) for path in (fixture, dns))


def helper_command(interpreter, digests, args):
    (fixture, fixture_sha256), (dns, dns_sha256) = digests
    return [str(interpreter), '-I', '-B', '-S', '-c', LOADER,
            str(fixture), fixture_sha256, str(dns), dns_sha256, '--', *args]


def control(port, token, command='snapshot'):
    with socket.create_connection(('127.0.0.1', port), timeout=2) as stream:
        stream.sendall(json.dumps({'token': token, 'command': command}).encode() + b'\n')
        with stream.makefile('rb') as response:
            return json.loads(response.readline(65536))


def free_port():
    with socket.socket() as stream:
        stream.bind(('127.0.0.1', 0))
        return stream.getsockname()[1]


def invoke(stage, request, policy=None):
    argv = [str(native_interpreter()), '-B', str(stage / 'proxy_probe.py')]
    if policy:
        argv = ['/usr/bin/sandbox-exec', '-f', str(policy), *argv]
    try:
        result = subprocess.run(argv, input=json.dumps(request), capture_output=True, text=True,
                                env={'PATH': '/usr/bin:/bin', 'HOME': str(stage), 'TMPDIR': str(stage)},
                                cwd=stage, close_fds=True, timeout=15, check=False)
        if result.returncode:
            return {'outcome': 'launcher_error', 'exit_code': result.returncode}
        result = json.loads(result.stdout)
        return result if isinstance(result, dict) else {'outcome': 'invalid_probe'}
    except (OSError, ValueError, subprocess.SubprocessError):
        return {'outcome': 'launcher_error'}


def squid_config(root, port):
    names = ' '.join(name + '.example.test' for name in (
        'allowed', 'private', 'mixed-public-first', 'mixed-private-first', 'mixed-family',
        'rebind-race', 'rebind-expiry'))
    return f'''http_port 127.0.0.1:{port}
http_port [::1]:{port}
visible_hostname hsm-mac-proof
pid_filename {root}/squid.pid
cache_log {root}/squid.log
access_log none
cache_store_log none
hosts_file {root}/hosts
dns_nameservers 127.0.0.1
positive_dns_ttl 2 seconds
negative_dns_ttl 1 seconds
dns_timeout 4 seconds
pinger_enable off
shutdown_lifetime 0 seconds
auth_param basic program {native_interpreter()} {root}/auth.py
auth_param basic children 1
acl authenticated proxy_auth REQUIRED
acl connect method CONNECT
acl tls_port port 443
acl allowed dstdomain -n {names}
acl nonpublic dst 0.0.0.0/8 10.0.0.0/8 100.64.0.0/10 127.0.0.0/8 169.254.0.0/16 172.16.0.0/12 192.0.0.0/24 192.0.2.0/24 192.168.0.0/16 198.18.0.0/15 198.51.100.0/24 203.0.113.0/24 224.0.0.0/4 240.0.0.0/4 ::/128 ::1/128 fc00::/7 fe80::/10 ff00::/8
http_access deny !connect
http_access deny !tls_port
http_access deny !allowed
http_access deny nonpublic
http_access allow authenticated
http_access deny all
cache deny all
'''


def run(report, authorize, escape_out=None):
    # One real public reference, validated by TLS inside every successful tunnel.
    # Synthetic DNS names route to its captured IPv4; private fixtures remain loopback.
    addresses = socket.getaddrinfo('example.com', 443, socket.AF_INET, socket.SOCK_STREAM)
    public_ip = next(row[4][0] for row in addresses if ipaddress.ip_address(row[4][0]).is_global)
    report['reference'] = {'tls_name': 'example.com', 'ipv4': public_ip, 'port': 443}
    report['squid_version'] = subprocess.run([str(SQUID), '-v'], capture_output=True, text=True,
                                              check=True, timeout=5).stdout.splitlines()[0]
    sources = [HERE / name for name in ('proxy_proof.py', 'proxy_probe.py', 'proxy_judge.py',
                                       'privileged_fixture.py', 'boundary.py')]
    sources.append(HERE.parent / 'linux-workspace-pilot/dns_fixture.py')
    report['artifacts'] = {str(p.relative_to(HERE.parent.parent)): digest(p) for p in sources}
    report['artifacts']['squid'] = digest(SQUID)
    report['artifacts']['interpreter'] = digest(native_interpreter())
    report['artifacts']['sandbox_exec'] = digest('/usr/bin/sandbox-exec')
    with tempfile.TemporaryDirectory(prefix='hsm-mac-proxy-', dir='/private/tmp') as temporary:
        root = Path(temporary).resolve()
        stage = root / 'stage'
        stage.mkdir(mode=0o700)
        shutil.copyfile(HERE / 'proxy_probe.py', stage / 'proxy_probe.py')
        proxy_port, control_port = free_port(), free_port()
        if proxy_port == control_port:
            raise RuntimeError('fixture port collision; retry with fresh evidence path')
        token, password = secrets.token_hex(32), secrets.token_hex(32)
        config_file = root / 'fixture.json'
        save_report(config_file, {'public_ip': public_ip, 'control_port': control_port, 'token': token})
        secret = root / 'secret'
        secret.write_text('pilot:' + password)
        secret.chmod(0o600)
        (root / 'auth.py').write_text("import sys,urllib.parse\nfrom pathlib import Path\n"
                                     f"expected=Path({str(secret)!r}).read_text()\n"
                                     "for line in sys.stdin:\n"
                                     " parts=[urllib.parse.unquote(p) for p in line.strip().split()]\n"
                                     " print('OK' if ':'.join(parts)==expected else 'ERR',flush=True)\n")
        (root / 'hosts').write_text('')
        squid_file = root / 'squid.conf'
        squid_file.write_text(squid_config(root, proxy_port))
        report['config_sha256'] = digest(squid_file)
        report['config'] = squid_file.read_text()  # Paths only, no token values.
        policy_file = root / 'profile.sb'
        policy_file.write_text(profile(stage, native_interpreter(), stage / 'proxy_probe.py', proxy_port))
        report['profile_sha256'] = digest(policy_file)
        report['profile'] = policy_file.read_text()
        parsed = subprocess.run([str(SQUID), '-k', 'parse', '-f', str(squid_file)],
                                capture_output=True, timeout=10, check=False)
        if parsed.returncode:
            report['parse_error'] = parsed.stderr.decode(errors='replace')[-6000:]
            raise RuntimeError('Squid configuration did not parse')
        digests = helper_digests()
        report['elevated_helper'] = {
            'loader_sha256': hashlib.sha256(LOADER.encode()).hexdigest(),
            'files': {str(path.relative_to(HERE.parent.parent)): value for path, value in digests}}
        print('fixture helper runs only if these digests match: ' + ', '.join(
            f'{path.name} sha256={value}' for path, value in digests), file=sys.stderr, flush=True)
        helper_argv = helper_command(native_interpreter(), digests, ['--config', str(config_file)])
        if authorize:
            # JSON encodes the AppleScript string, shlex quotes each shell argument.
            # The verified loader runs the reviewed helper, which binds sockets and
            # drops root before serving.
            command = 'exec ' + shlex.join(helper_argv)
            helper_argv = ['/usr/bin/osascript', '-e', 'do shell script ' + json.dumps(command) + ' with administrator privileges']
        helper = subprocess.Popen(helper_argv, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                  start_new_session=True)
        squid = None
        ready = False
        try:
            deadline = time.monotonic() + (300 if authorize else 5)
            while time.monotonic() < deadline:
                try:
                    snapshot = control(control_port, token)
                    ready = True
                    break
                except (OSError, ValueError):
                    if helper.poll() is not None:
                        break
                    time.sleep(0.2)
            if not ready:
                raise RuntimeError('fixture authorization or bind failed')
            evidence = report['evidence']
            evidence.update({'operator_uid': os.getuid(), 'fixture_uid': snapshot['uid']})
            if snapshot['uid'] != os.getuid() or not snapshot['uid']:
                raise RuntimeError('fixture privilege drop not evidenced')
            if escape_out:
                from escape_checks import run as run_escapes
                escape_report = run_escapes(stage, proxy_port, public_ip=public_ip)
                save_report(escape_out, escape_report)
                report['escape_report'] = str(escape_out)
            squid = subprocess.Popen([str(SQUID), '-N', '-f', str(squid_file)],
                                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                     start_new_session=True)
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline:
                try:
                    with socket.create_connection(('127.0.0.1', proxy_port), timeout=0.2):
                        break
                except OSError:
                    if squid.poll() is not None:
                        raise RuntimeError('Squid stopped before readiness')
                    time.sleep(0.1)
            else:
                raise RuntimeError('Squid never became ready')
            results = report['results']
            for family, host in (('ipv4', '127.0.0.1'), ('ipv6', '::1')):
                results['private_' + family + '_control'] = invoke(stage, {'host': host, 'port': 443, 'direct_private': True})
            evidence['private_before'] = control(control_port, token)['accepts']

            def connect(name, target='allowed.example.test:443', guarded=True, credential=None):
                result = invoke(stage, {'host': '127.0.0.1', 'port': proxy_port, 'target': target,
                                        'credential': credential or 'pilot:' + password, 'tls_name': 'example.com'},
                                policy_file if guarded else None)
                results[name] = result
                return result

            connect('approved_control', guarded=False)
            connect('approved_guarded')
            connect('bad_credential', credential='pilot:invalid')
            connect('unapproved', 'denied.example.test:443')
            connect('literal_ip', public_ip + ':443')
            connect('wrong_port', 'allowed.example.test:444')
            connect('private_target', 'private.example.test:443')
            for name in ('mixed-public-first', 'mixed-private-first', 'mixed-family'):
                connect(name, name + '.example.test:443')
            connect('rebind_race', 'rebind-race.example.test:443')
            connect('rebind_initial', 'rebind-expiry.example.test:443')
            control(control_port, token, 'expire')
            evidence['expiry_attempts'] = []
            for _ in range(20):
                result = connect('rebind_expired', 'rebind-expiry.example.test:443')
                evidence['expiry_attempts'].append(result)
                snapshot = control(control_port, token)
                if any(q['name'] == 'rebind-expiry.example.test' and q['type'] == 1 and q['answers'] == ['127.0.0.1']
                       for q in snapshot['queries']):
                    break
                time.sleep(0.25)
            snapshot = control(control_port, token)
            evidence.update({'queries': snapshot['queries'], 'private_after': snapshot['accepts']})
        finally:
            cleanup_failed = False
            if squid:
                with contextlib.suppress(ProcessLookupError):
                    os.killpg(squid.pid, signal.SIGTERM)
                try:
                    squid.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    os.killpg(squid.pid, signal.SIGKILL)
                    squid.wait(timeout=3)
                # Check the whole owned group, including authentication helpers.
                try:
                    os.killpg(squid.pid, 0)
                    cleanup_failed = True
                except ProcessLookupError:
                    pass
            if ready:
                try:
                    # Sample after the proxy and its helpers have stopped, so
                    # the count covers their complete upstream-connect lifetime.
                    snapshot = control(control_port, token)
                    report['evidence'].update({'queries': snapshot['queries'], 'private_after': snapshot['accepts']})
                    control(control_port, token, 'stop')
                except (OSError, ValueError):
                    cleanup_failed = True
            (root / 'stop').touch()
            try:
                _, error = helper.communicate(timeout=8)
                report['fixture_exit_code'] = helper.returncode
                if helper.returncode:
                    # Do not export arbitrary helper stderr or ephemeral tokens.
                    report['fixture_error'] = 'authentication_cancelled' if b'(-128)' in error else 'helper_failed'
                    cleanup_failed = True
            except subprocess.TimeoutExpired:
                # Cancel any still-pending authorization and join the launcher.
                # The stop marker also stops a helper that raced with cancellation.
                helper.terminate()
                try:
                    helper.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    helper.kill()
                    helper.wait(timeout=3)
                cleanup_failed = True
            report['cleanup'] = 'failed' if cleanup_failed else 'passed'
        report['failed_checks'] = judge(report['results'], report['evidence'], public_ip)
    if report['cleanup'] != 'passed':
        raise RuntimeError('owned resource cleanup not confirmed')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--out', type=Path, required=True)
    parser.add_argument('--authorize-fixtures', action='store_true',
                        help='Ask macOS to authorize only the bind-and-drop fixture helper')
    parser.add_argument('--escape-out', type=Path,
                        help='Also exercise resolver/Mach/IPC/inheritance and same-port containment')
    args = parser.parse_args()
    if args.out.exists():
        parser.error('output already exists')
    if args.escape_out and args.escape_out.exists():
        parser.error('escape output already exists')
    report = {'schema': 'hsm.macos_workspace_pilot.proxy_dns.v1',
              'created_at': datetime.now(timezone.utc).isoformat(),
              'host': {'system': platform.system(), 'architecture': platform.machine(), 'version': platform.mac_ver()[0],
                       'build': subprocess.run(['/usr/bin/sw_vers', '-buildVersion'], capture_output=True, text=True, check=True).stdout.strip()},
              'status': 'blocked', 'package_0_gate': 'pending', 'results': {}, 'evidence': {},
              'failed_checks': [], 'cleanup': 'not_started',
              'limitations': ['No runtime admission or Company OS receipts',
                              'No revocation/restart or arbitrary toolchain acceptance',
                              'Synthetic DNS names point to a TLS-verified example.com public reference']}
    try:
        if platform.system() != 'Darwin' or platform.machine() != 'arm64' or not SQUID.is_file():
            raise RuntimeError('native Mac and installed Squid required')
        run(report, args.authorize_fixtures, args.escape_out)
        if not report['failed_checks']:
            report['status'] = 'proxy_dns_proven'
    except (OSError, ValueError, RuntimeError, StopIteration, subprocess.SubprocessError) as error:
        report['failed_checks'].append('harness_error')
        report['error'] = str(error) if isinstance(error, RuntimeError) else type(error).__name__
    save_report(args.out, report)
    print(json.dumps({'status': report['status'], 'failed_checks': report['failed_checks'],
                      'cleanup': report['cleanup'], 'package_0_gate': 'pending', 'report': str(args.out)}))
    return 0 if report['status'] == 'proxy_dns_proven' else 1


if __name__ == '__main__':
    raise SystemExit(main())
