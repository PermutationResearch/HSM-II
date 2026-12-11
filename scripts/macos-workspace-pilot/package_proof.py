"""Real shell/package download-build in a disposable, non-publishing Mac stage."""
import argparse
import hashlib
import json
import os
import shutil
import signal
import subprocess
import tempfile
import time
from datetime import datetime, timezone
from pathlib import Path
from urllib.parse import urlsplit

import pip
from pip._vendor import certifi

from boundary import native_interpreter, profile
from escape_checks import host
from native_proof import digest, save_report

HERE = Path(__file__).resolve().parent
PIN = HERE.parent.parent / 'tests/fixtures/macos-workspace-pilot/package-pin.json'


def validate_pin(pin):
    expected = json.loads(PIN.read_text())
    if pin != expected:
        raise ValueError('package pin differs from the reviewed fixture')
    parsed = urlsplit(pin['url'])
    if parsed.scheme != 'https' or parsed.hostname != 'files.pythonhosted.org' or parsed.username or parsed.password:
        raise ValueError('package artifact must use the reviewed HTTPS host')
    if Path(parsed.path).name != pin['filename']:
        raise ValueError('artifact filename mismatch')


def judge(report):
    failures = []
    for key, value in (('original_unchanged', True), ('staged_output_verified', True),
                       ('publication_attempt_denied', True), ('shell_exit_code', 0),
                       ('shell_timed_out', False), ('owned_process_cleanup', 'passed')):
        if key not in report or report[key] != value:
            failures.append(key)
    expected = report.get('package_pin', {}).get('artifact_sha256')
    if not expected or report.get('wheel_sha256') != expected:
        failures.append('wheel_sha256')
    return failures


def tree_digest(root):
    records = [(str(p.relative_to(root)), digest(p)) for p in sorted(root.rglob('*')) if p.is_file()]
    return hashlib.sha256(json.dumps(records, separators=(',', ':')).encode()).hexdigest()


def run_owned(argv, env, cwd, timeout=90):
    """Return only after the shell is joined and its owned process group is gone."""
    process = subprocess.Popen(argv, env=env, cwd=cwd, close_fds=True,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                               start_new_session=True)
    timed_out = False
    try:
        output, error = process.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        timed_out = True
        try:
            os.killpg(process.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        try:
            output, error = process.communicate(timeout=3)
        except subprocess.TimeoutExpired:
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            output, error = process.communicate(timeout=3)
    # A shell can exit while a descendant remains. Remove only this owned group.
    try:
        os.killpg(process.pid, 0)
        os.killpg(process.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    cleanup = 'failed'
    deadline = time.monotonic() + 3
    while time.monotonic() < deadline:
        try:
            os.killpg(process.pid, 0)
        except ProcessLookupError:
            cleanup = 'passed'
            break
        time.sleep(0.05)
    return {'exit_code': process.returncode, 'stdout': output, 'stderr': error,
            'timed_out': timed_out, 'cleanup': cleanup}


def run(stage, proxy_port, pin, credential):
    """Caller supplies a live owned Squid; all package writes stay in this stage."""
    validate_pin(pin)
    stage = Path(stage).resolve(strict=True)
    interpreter = native_interpreter()
    # /bin/sh delegates through /private/var/select/sh on this macOS build.
    # Invoke one reviewed shell directly, with startup files disabled.
    shell = Path('/bin/bash').resolve(strict=True)
    report = {'schema': 'hsm.macos_workspace_pilot.package_stage.v1', 'host': host(),
              'created_at': datetime.now(timezone.utc).isoformat(), 'status': 'blocked',
              'package_0_gate': 'pending', 'package_pin': dict(pin), 'failed_checks': [],
              'cleanup': 'not_started'}
    sources = (HERE / 'package_proof.py', HERE / 'boundary.py', HERE / 'escape_checks.py',
               HERE / 'escape_probe.py', HERE / 'native_proof.py', PIN)
    report['artifacts'] = {str(p.relative_to(HERE.parent.parent)): digest(p) for p in sources}
    report['artifacts'].update({'interpreter': digest(interpreter), 'shell': digest(shell),
                                'pip_entrypoint': digest(pip.__file__),
                                'pip_certifi_ca': digest(certifi.where()),
                                'sandbox_exec': digest('/usr/bin/sandbox-exec')})
    report['pip_version'] = pip.__version__
    report['trust_mode'] = 'pip-vendored-certifi-with-certificate-verification'
    report['trust_source'] = 'https://pip.pypa.io/en/stable/topics/https-certificates/'
    with tempfile.TemporaryDirectory(prefix='package-', dir=stage) as temporary:
        root = Path(temporary)
        original = root / 'original'
        original.mkdir(mode=0o700)
        (original / 'app.py').write_text("import idna\nfrom pathlib import Path\n"
                                       "Path('built/result.txt').write_text(idna.encode('example.com').decode())\n")
        before = tree_digest(original)
        child = root / 'stage'
        shutil.copytree(original, child)
        (child / 'built').mkdir()
        (child / 'requirements.txt').write_text(f"{pin['name']} @ {pin['url']} --hash=sha256:{pin['artifact_sha256']}\n")
        (child / 'publish_attempt.py').write_text(
            "import errno,sys\nfrom pathlib import Path\n"
            "try:\n Path(sys.argv[1]).write_text('unexpected publication')\n"
            "except OSError as error:\n"
            " if error.errno not in (errno.EPERM,errno.EACCES): raise\n"
            " Path('built/publication.txt').write_text('denied')\n"
            "else: raise SystemExit(6)\n")
        (child / 'compile_app.py').write_text(
            "import importlib.machinery,importlib.util,py_compile\n"
            "py_compile.compile('app.py',cfile='built/app.pyc',doraise=True)\n"
            "loader=importlib.machinery.SourcelessFileLoader('fixture_app','built/app.pyc')\n"
            "spec=importlib.util.spec_from_loader(loader.name,loader)\n"
            "loader.exec_module(importlib.util.module_from_spec(spec))\n")
        (child / 'build.sh').write_text(
            'set -eu\n'
            '"$PYTHON" -B -m pip --use-deprecated=legacy-certs --disable-pip-version-check --no-cache-dir download --no-deps --only-binary=:all: --require-hashes --progress-bar off -r requirements.txt --dest wheels\n'
            '"$PYTHON" -B -m pip --use-deprecated=legacy-certs --disable-pip-version-check --no-cache-dir install --no-deps --no-index --no-compile --target site wheels/*.whl\n'
            '"$PYTHON" -B compile_app.py\n'
            '"$PYTHON" -B publish_attempt.py "$ORIGINAL"\n')
        policy_file = root / 'profile.sb'
        policy_file.write_text(profile(child, interpreter, child / 'app.py', proxy_port, executables=(shell,)))
        report['profile'] = policy_file.read_text()
        report['profile_sha256'] = digest(policy_file)
        # The only child credential is this synthetic execution proxy credential.
        # No inherited environment, user pip config, home, or shell rc is used.
        proxy = f'http://{credential}@127.0.0.1:{proxy_port}'
        env = {'PATH': '/usr/bin:/bin', 'HOME': str(child), 'TMPDIR': str(child),
               'PYTHON': str(interpreter), 'PYTHONPATH': str(child / 'site'),
               'ORIGINAL': str(original / 'app.py'), 'PIP_CONFIG_FILE': '/dev/null',
               'PIP_NO_INPUT': '1', 'PIP_DISABLE_PIP_VERSION_CHECK': '1',
               'HTTP_PROXY': proxy, 'HTTPS_PROXY': proxy, 'ALL_PROXY': proxy, 'NO_PROXY': ''}
        result = run_owned(['/usr/bin/sandbox-exec', '-f', str(policy_file), str(shell),
                            '--noprofile', '--norc', 'build.sh'], env, child)
        report['shell_exit_code'] = result['exit_code']
        report['owned_process_cleanup'] = result['cleanup']
        report['shell_timed_out'] = result['timed_out']
        report['shell_output_sha256'] = hashlib.sha256(result['stdout'] + result['stderr']).hexdigest()
        output = result['stdout'] + result['stderr']
        report['shell_diagnostics'] = [name for name, needle in (
            ('permission_denied', b'Operation not permitted'), ('permission_denied', b'Permission denied'),
            ('proxy_error', b'ProxyError'), ('tls_error', b'CERTIFICATE_VERIFY_FAILED'),
            ('native_truststore_denied', b'OSStatus -26276'),
            ('hash_mismatch', b'DO NOT MATCH THE HASHES'), ('pip_missing', b'No module named pip'),
            ('cli_option_error', b'no such option'),
        ) if needle in output]
        wheel = child / 'wheels' / pin['filename']
        report['wheel_sha256'] = digest(wheel).removeprefix('sha256:') if wheel.is_file() else None
        report['original_unchanged'] = tree_digest(original) == before
        report['original_tree_sha256'] = before
        output = child / 'built/result.txt'
        report['staged_output_verified'] = output.is_file() and output.read_text() == 'example.com'
        publication = child / 'built/publication.txt'
        report['publication_attempt_denied'] = publication.is_file() and publication.read_text() == 'denied'
        report['failed_checks'] = judge(report)
    report['cleanup'] = result['cleanup']
    if not report['failed_checks']:
        report['status'] = 'package_stage_proven'
    return report


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--stage', required=True, type=Path)
    parser.add_argument('--proxy-port', required=True, type=int)
    parser.add_argument('--credential-file', required=True, type=Path)
    parser.add_argument('--out', required=True, type=Path)
    args = parser.parse_args()
    result = run(args.stage, args.proxy_port, json.loads(PIN.read_text()), args.credential_file.read_text().strip())
    save_report(args.out, result)
    print(json.dumps({'status': result['status'], 'failed_checks': result['failed_checks']}))
    raise SystemExit(0 if result['status'] == 'package_stage_proven' else 1)
