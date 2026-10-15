import hashlib
import json
import os
from pathlib import Path
import signal
import shutil
import tomllib
import subprocess
import sys
import time


SOURCE = Path('/Users/cno/hyper-stigmergic-morphogenesisII/external/company-os-desktop')
TARGET = Path('/private/tmp/zeron-repair-01a13466-app')
RECEIPTS = Path('/private/tmp/zeron-final-desktop-build-01a13466')


def digest(path):
    h = hashlib.sha256()
    with path.open('rb') as handle:
        for block in iter(lambda: handle.read(4 * 1024 * 1024), b''):
            h.update(block)
    return h.hexdigest()


def snapshot():
    names = subprocess.check_output(
        ['git', 'ls-files', '--cached', '--others', '--exclude-standard', '-z'],
        cwd=SOURCE,
    ).split(b'\0')
    entries = []
    for raw in sorted(set(names)):
        if not raw:
            continue
        name = os.fsdecode(raw)
        path = SOURCE / name
        if path.is_symlink():
            entry = {'path': name, 'symlink': os.readlink(path)}
        elif path.is_file():
            entry = {'path': name, 'bytes': path.stat().st_size, 'sha256': digest(path)}
        elif path.is_dir():
            entry = {'path': name, 'directory': True}
        else:
            entry = {'path': name, 'missing': True}
        entries.append(entry)
    return entries


def preserve_workspace_outputs():
    # A bounded compiler slot permits no cache copies. Detach only owned
    # workspace output links; retain their verified old backing and journal.
    names = []
    workspace = tomllib.loads((SOURCE / 'Cargo.toml').read_text())
    for member in workspace['workspace']['members']:
        package = tomllib.loads((SOURCE / member / 'Cargo.toml').read_text()).get('package', {})
        if isinstance(package.get('name'), str):
            names.append('lib' + package['name'].replace('-', '_') + '-')
    history_path = RECEIPTS / 'historical-workspace-outputs.json'
    history = {row['cache_path']: row for row in json.loads(history_path.read_text())} if history_path.exists() else {}
    entries = []
    for artifact in (TARGET / 'debug/deps').iterdir():
        if not artifact.is_symlink() or artifact.suffix not in ('.rlib', '.rmeta', '.dylib'):
            continue
        if not any(artifact.name.startswith(name) for name in names):
            continue
        backing = artifact.resolve()
        assert backing.is_relative_to(Path('/Volumes/HSMAuditBuildCache'))
        sha = digest(backing)
        if str(artifact) in history:
            assert str(backing) == history[str(artifact)]['old_backing'] and sha == history[str(artifact)]['sha256'], 'historically verified workspace backing changed'
        entries.append({'cache_path': str(artifact), 'old_backing': str(backing),
                        'recoverable_copy': str(backing), 'sha256': sha})
    journal = RECEIPTS / 'recoverable-workspace-outputs.json'
    journal.write_text(json.dumps(entries, indent=2) + '\n')
    for row in entries:
        artifact = Path(row['cache_path'])
        assert artifact.is_symlink() and artifact.resolve() == Path(row['old_backing'])
        artifact.unlink()


def main():
    RECEIPTS.mkdir(mode=0o700, exist_ok=True)
    release_path = RECEIPTS / 'release.json'
    if not release_path.is_file() or json.loads(release_path.read_text()).get('allowed') is not True:
        raise RuntimeError('native build held for prioritized integration; explicit root release required')
    expected = json.loads((RECEIPTS / 'expected-native-inputs.json').read_text())
    assert all(digest(SOURCE / name) == sha for name, sha in expected.items()), 'verified native input changed before build'
    release = json.loads(release_path.read_text())
    slot_seconds = int(release['slot_seconds'])
    assert 1 <= slot_seconds <= 900, 'native compiler lease must be at most15 minutes'
    slot_deadline = None
    fs = os.statvfs('/private/tmp')
    assert fs.f_bavail * fs.f_frsize >= 1536 * 1024 * 1024, 'internal reserve below existing 1.5GiB guard'
    preserve_workspace_outputs()
    before = snapshot()
    (RECEIPTS / 'source-before.json').write_text(json.dumps(before, indent=2) + '\n')
    env = os.environ.copy()
    env.update(
        CARGO_TARGET_DIR=str(TARGET), CARGO_PROFILE_DEV_DEBUG='0',
        CARGO_PROFILE_TEST_DEBUG='0', CARGO_INCREMENTAL='0',
        CARGO_BUILD_JOBS='1', RUSTC_WRAPPER='', RUSTC_WORKSPACE_WRAPPER='',
        RUSTUP_AUTO_INSTALL='0',
    )
    temporary = Path('/Volumes/HSMAuditBuildCache/zeron-native-temporary-01a13466')
    assert temporary.is_dir() and not temporary.is_symlink() and temporary.stat().st_uid == os.getuid()
    assert temporary.stat().st_mode & 0o777 == 0o700
    assert TARGET.is_symlink() and TARGET.resolve() == Path('/Volumes/HSMAuditBuildCache/zeron-native-target-01a13466')
    env['TMPDIR'] = str(temporary) + '/'
    log = RECEIPTS / 'build.log'
    started = time.monotonic()
    abort = None
    child = None
    def emit(value):
        try:
            print(value, flush=True)
        except OSError:
            sys.stdout = open(os.devnull, 'w')
    def interrupted(number, frame):
        nonlocal abort
        abort = 'owned build cancelled'
    def join_owned():
        if child is not None and child.poll() is None:
            os.killpg(child.pid, signal.SIGTERM)
            try:
                child.wait(timeout=10)
            except subprocess.TimeoutExpired:
                os.killpg(child.pid, signal.SIGKILL)
                child.wait()
    import atexit
    atexit.register(join_owned)
    signal.signal(signal.SIGTERM, interrupted)
    signal.signal(signal.SIGINT, interrupted)
    with log.open('wb') as output:
        child = subprocess.Popen(
            ['cargo', '+1.97.0', 'build', '--locked', '--offline', '-p', 'company-os-desktop'],
            cwd=SOURCE, env=env, stdout=output, stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        slot_deadline = time.time() + slot_seconds
        (RECEIPTS / 'compiler-lease.json').write_text(json.dumps({'pid': child.pid, 'started_unix': time.time(), 'deadline_unix': slot_deadline, 'seconds': slot_seconds}) + '\n')
        (RECEIPTS / 'progress.json').write_text(json.dumps({'status': 'running', 'pid': child.pid, 'log': str(log)}) + '\n')
        emit(json.dumps({'pid': child.pid, 'log': str(log)}))
        while child.poll() is None:
            fs = os.statvfs('/private/tmp')
            free = fs.f_bavail * fs.f_frsize
            external_fs = os.statvfs(TARGET)
            external_free = external_fs.f_bavail * external_fs.f_frsize
            with (RECEIPTS / 'disk-samples.jsonl').open('a') as samples:
                samples.write(json.dumps({'unix': time.time(), 'internal_free_bytes': free, 'external_free_bytes': external_free}) + '\n')
            if abort or time.time() >= slot_deadline or free < 1536 * 1024 * 1024 or external_free < 2 * 1024 * 1024 * 1024 or time.monotonic() - started > 2700:
                abort = abort or ('priority slot deadline' if time.time() >= slot_deadline else ('internal disk floor' if free < 1536 * 1024 * 1024 else ('external disk floor' if external_free < 2 * 1024 * 1024 * 1024 else 'owned build timeout')))
                os.killpg(child.pid, signal.SIGTERM)
                try:
                    child.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    os.killpg(child.pid, signal.SIGKILL)
                    child.wait()
                break
            time.sleep(2)
        code = child.wait()
    recoverable = json.loads((RECEIPTS / 'recoverable-workspace-outputs.json').read_text())
    recoverable_intact = all(digest(Path(row['recoverable_copy'])) == row['sha256'] for row in recoverable)
    for row in recoverable:
        local = Path(row['cache_path'])
        if not local.exists() and not local.is_symlink():
            local.symlink_to(row['old_backing'])
    after = snapshot()
    (RECEIPTS / 'source-after.json').write_text(json.dumps(after, indent=2) + '\n')
    receipt = {'exit': code, 'abort': abort, 'source_unchanged': before == after,
               'recoverable_workspace_outputs_intact': recoverable_intact,
               'elapsed_seconds': round(time.monotonic() - started),
               'source_root': str(SOURCE), 'target': str(TARGET), 'log': str(log)}
    binary = TARGET / 'debug/company-os-desktop'
    macho_valid = False
    if code == 0 and binary.is_file():
        inspection = subprocess.run(['/usr/bin/otool', '-l', str(binary)],
                                    stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                    timeout=30)
        (RECEIPTS / 'macho-inspection.stdout').write_bytes(inspection.stdout)
        (RECEIPTS / 'macho-inspection.stderr').write_bytes(inspection.stderr)
        macho_valid = inspection.returncode == 0 and b'LC_SEGMENT_64' in inspection.stdout
    receipt['macho_load_commands_valid'] = macho_valid if code == 0 and binary.is_file() else None
    receipt['macho_load_commands_status'] = 'ran' if code == 0 and binary.is_file() else 'skipped: no completed build'
    if code == 0 and before == after and recoverable_intact and macho_valid and binary.is_file():
        receipt.update(binary=str(binary), bytes=binary.stat().st_size, sha256=digest(binary))
    (RECEIPTS / 'receipt.json').write_text(json.dumps(receipt, indent=2) + '\n')
    emit(json.dumps(receipt))
    emit('\n'.join(log.read_text(errors='replace').splitlines()[-15:]))
    return code if code else (75 if abort or before != after or not recoverable_intact or not macho_valid else 0)


if __name__ == '__main__':
    raise SystemExit(main())
