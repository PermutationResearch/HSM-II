"""Build only the frozen private candidate after its core/data rehearsal passes."""
from pathlib import Path
import datetime, hashlib, json, os, signal, subprocess, sys, time

ROOT = Path(__file__).resolve().parents[3]
PROOF = ROOT / 'tasks/session-integration-recovery-01a134ae/legacy-profile/proof'
RECORD = json.loads((PROOF / 'private-implementation.json').read_text())
CHECKOUT = Path(RECORD['candidate'])
OUT = CHECKOUT.parent / 'full-app-build'
OUT.mkdir(mode=0o700, exist_ok=False)
CORE_PATH = Path(sys.argv[2]).resolve()
CORE = json.loads(CORE_PATH.read_text())
DATA = json.loads(Path(sys.argv[1]).read_text())
assert CORE['status'] == 'core_builds_and_four_pure_tests_passed'
assert len(CORE['pure_tests']) == 4 and all(test['status'] == 'passed' and test['exit_code'] == 0 for test in CORE['pure_tests'])
assert len(CORE['stages']) == 2 and all(stage['status'] == 'passed' and stage['exit_code'] == 0 for stage in CORE['stages'])
assert DATA['status'] == 'schema_and_core_rehearsal_passed'
assert CORE['source_tree'] == DATA['source_tree'] == RECORD['source_tree']
assert DATA['operating_data_used'] is False and DATA['test_counts_verified'] is True
INPUTS = json.loads((CHECKOUT / '.git/legacy-profile-evidence/compile-inputs.json').read_text())
assert INPUTS['source_tree'] == RECORD['source_tree']
TARGET = Path('/Volumes/HSMAuditBuildCache/hsm-console-chat-fix-1013/target')
TMP = Path('/Volumes/HSMAuditBuildCache/session-integration-20261013-01a134ae/compiler-tmp')
CONSOLE = json.loads((ROOT / '.codex/session-integration-01a134ae/console-phase2-subsection.json').read_text())

def now():
    return datetime.datetime.now(datetime.timezone.utc).isoformat()

def check_source():
    assert subprocess.check_output(['git', '-C', str(CHECKOUT), 'write-tree'], text=True).strip() == RECORD['source_tree']
    assert not subprocess.check_output(['git', '-C', str(CHECKOUT), 'diff', '--name-only'], text=True).strip()
    for path, pin in RECORD['source_sha256'].items():
        assert hashlib.sha256((CHECKOUT / path).read_bytes()).hexdigest() == pin, path

env = {key: os.environ[key] for key in ['PATH', 'HOME', 'USER', 'LOGNAME', 'LANG', 'LC_ALL'] if key in os.environ}
env.update({'TMPDIR': str(TMP), 'HSM_CARGO_TARGET_DIR': str(TARGET),
            'CARGO_BUILD_JOBS': '1', 'CARGO_INCREMENTAL': '0', 'CARGO_PROFILE_DEV_DEBUG': '0',
            'RUSTUP_TOOLCHAIN': '1.97.0', 'RUSTUP_AUTO_INSTALL': '0', 'RUSTC_WRAPPER': '',
            'CARGO_BUILD_RUSTC_WRAPPER': '', 'HSM_COMPANY_OS_IGNORE_ENV_FILES': '1', 'SQLX_OFFLINE': 'true',
            'HSM_CARGO_MIN_FREE_KIB': '2621440', 'HSM_VERIFIED_MIGRATION_MANIFEST': INPUTS['canonical_manifest'],
            'HSM_VERIFIED_LEGACY493_MANIFEST': INPUTS['legacy_manifest']})
command = ['bash', 'scripts/cargo-reliable.sh', 'build', '--locked', '--offline', '--bin', 'hsm_console', '--message-format=json']
state = {'schema': 'hsm.integration.actual_app_build_supervisor.v1', 'source_tree': RECORD['source_tree'],
         'status': 'running', 'started_at': now(), 'command': command, 'database_connected': False,
         'core_data_receipt': str(Path(sys.argv[1]).resolve()), 'core_compile_state': str(CORE_PATH), 'budget_seconds': 1200}

def save():
    (OUT / 'state.json').write_text(json.dumps(state, indent=2) + '\n')

def stop_owned(process):
    if process.poll() is None:
        assert os.getpgid(process.pid) == process.pid
        os.killpg(process.pid, signal.SIGTERM)
        try:
            process.wait(timeout=20)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGKILL)
            process.wait(timeout=10)

check_source()
start = time.monotonic()
stdout_path = OUT / 'cargo.stdout.jsonl'
stderr_path = OUT / 'cargo.stderr.log'
process = None
try:
    with stdout_path.open('x') as stdout, stderr_path.open('x') as stderr:
        process = subprocess.Popen(command, cwd=CHECKOUT, env=env, stdout=stdout, stderr=stderr, start_new_session=True)
        state.update(pid=process.pid, pgid=process.pid)
        save()
        print(json.dumps({'pid': process.pid, 'source_tree': RECORD['source_tree'], 'state': str(OUT / 'state.json')}), flush=True)
        while process.poll() is None:
            low = []
            for path in [Path('/private/tmp'), TARGET]:
                usage = os.statvfs(path)
                free = usage.f_bavail * usage.f_frsize
                if free < 2621440 * 1024:
                    low.append({'path': str(path), 'free_bytes': free})
            if low or time.monotonic() - start > 1200:
                state['guard'] = {'low_space': low, 'deadline_exceeded': time.monotonic() - start > 1200}
                stop_owned(process)
                break
            time.sleep(2)
        state['exit_code'] = process.wait()
        if state['exit_code']:
            raise RuntimeError(f"actual full build failed: {state['exit_code']}")
    check_source()
    rows = []
    for line in stdout_path.read_text().splitlines():
        try:
            row = json.loads(line)
        except json.JSONDecodeError:
            continue
        if row.get('reason') == 'compiler-artifact' and row['target']['name'] == 'hsm_console' and row.get('executable'):
            rows.append(row)
    assert len(rows) == 1, 'one actual hsm_console artifact required'
    binary = Path(rows[0]['executable'])
    assert binary.is_file() and not binary.is_symlink()
    pin = hashlib.sha256(binary.read_bytes()).hexdigest()
    backup = TMP.parent / f"verified-backend-phase2-{RECORD['source_tree'][:12]}"
    backup.mkdir(mode=0o700, exist_ok=False)
    os.link(binary, backup / 'hsm_console')
    receipt = {'schema': 'hsm.legacy493.actual_app_build.v1', 'exit_code': 0, 'source_tree': RECORD['source_tree'],
               'binary': str(binary), 'binary_sha256': pin, 'binary_bytes': binary.stat().st_size,
               'preserved_binary': str(backup / 'hsm_console'), 'actual_cargo_stdout': str(stdout_path),
               'actual_cargo_stderr': str(stderr_path), 'console': CONSOLE,
               'private_fixture_compile_inputs': str(CHECKOUT / '.git/legacy-profile-evidence/compile-inputs.json'),
               'real_publication': False, 'operating_rollout': False}
    (OUT / 'app-build-receipt.json').write_text(json.dumps(receipt, indent=2) + '\n')
    state.update(status='full_default_backend_built', binary_sha256=pin, receipt=str(OUT / 'app-build-receipt.json'))
except BaseException as error:
    state.update(status='failed', failure=str(error))
    raise
finally:
    if process is not None:
        stop_owned(process)
    state.update(completed_at=now(), elapsed_seconds=round(time.monotonic() - start, 2))
    save()
    print(json.dumps(state), flush=True)
