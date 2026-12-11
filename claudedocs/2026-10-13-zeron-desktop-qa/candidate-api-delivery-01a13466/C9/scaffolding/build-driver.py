#!/usr/bin/env python3
"""Build frozen C9; own cancellation, durable progress, logs and disk bound."""
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import time
from datetime import datetime, timezone, timedelta

CANDIDATE = Path('/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5/checkout')
TARGET = CANDIDATE / 'target/company-os-commands'
OWNED = Path('/private/tmp/zeron-candidate-api-acceptance-01a13466/C9-scaffolding')
EXPECTED = 'b108ff48856cdc253a8b63774a7cf7fbe08f905b'
FLOOR = 2560 * 1024 * 1024
PACKAGES = {'hyper-stigmergy':'hsm_console', 'company-os-command-runner':'company-os-command-runner', 'company-os-provider-broker-cli':'company-os-provider-broker-cli', 'company-os-credentials':'company-os-credentials', 'company-os-provider-evidence-cli':'company-os-provider-evidence'}
assert sys.argv[1:] in [[], ['--cached'], ['--plan']]
cached = sys.argv[1:] == ['--cached']
commands = [['cargo', '+1.97.0', 'build', '--locked', '--offline']]
for package, binary in PACKAGES.items():
    commands[0] += ['-p', package, '--bin', binary]
commands += [['cargo', '+1.97.0', 'test', '--locked', '--offline', '-p', 'company-os-credentials', '--test', 'desktop_agent_binding', '--no-run']]
if sys.argv[1:] == ['--plan']:
    print(json.dumps({'source_root':str(CANDIDATE), 'tree':EXPECTED, 'target':str(TARGET), 'commands':commands, 'floor_bytes':FLOOR}, indent=2))
    raise SystemExit(0)
# Explicit parent release is required before build or runtime execution.
def require_current_release():
    release = json.loads((OWNED / 'release.json').read_text())
    assert release.get('allowed') is True and release.get('tree') == EXPECTED, 'C9 execution remains held'
require_current_release()

def tree():
    return subprocess.check_output(['git','write-tree'], cwd=CANDIDATE, text=True).strip()
def available():
    value = os.statvfs('/private/tmp')
    return value.f_bavail * value.f_frsize
def digest(path):
    value = hashlib.sha256()
    with path.open('rb') as stream:
        while part := stream.read(1024 * 1024): value.update(part)
    return value.hexdigest()
assert tree() == EXPECTED
subprocess.run(['git','diff','--quiet'],cwd=CANDIDATE,check=True)
assert TARGET.is_dir() and not TARGET.is_symlink()
assert available() >= FLOOR
# Explicitly selected changed package outputs must be local before rustc/linker
# runs. Saved C7 external backing remains immutable and is verified afterward.
protection = OWNED / 'protect-rebuild-cache.py'
subprocess.run([sys.executable, str(protection), '--detach'], check=True)
allowed = ['PATH','HOME','USER','LOGNAME','TMPDIR','LANG','LC_ALL','SYSTEMROOT','CARGO_HOME','RUSTUP_HOME','SDKROOT','MACOSX_DEPLOYMENT_TARGET','LIBRARY_PATH']
env = {name:os.environ[name] for name in allowed if name in os.environ}
external_tmp = Path('/Volumes/HSMAuditBuildCache/zeron-C9-api-tmp-01a13466')
assert external_tmp.is_dir() and not external_tmp.is_symlink()
assert external_tmp.stat().st_uid == os.getuid() and external_tmp.stat().st_mode & 0o777 == 0o700
env['TMPDIR'] = str(external_tmp)
env.update(CARGO_TARGET_DIR=str(TARGET), CARGO_PROFILE_DEV_DEBUG='0', CARGO_PROFILE_TEST_DEBUG='0', CARGO_INCREMENTAL='0', CARGO_BUILD_JOBS='1', RUSTC_WRAPPER='', RUSTC_WORKSPACE_WRAPPER='', CARGO_BUILD_RUSTC_WRAPPER='', CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER='', HSM_COMPANY_OS_IGNORE_ENV_FILES='1', RUSTUP_AUTO_INSTALL='0')
started = None
started_utc = None
deadline_utc = None
limit = 180 if cached else 1200
abort = None
def interrupted(number, frame):
    global abort
    abort = 'owned build cancelled'
signal.signal(signal.SIGTERM, interrupted)
signal.signal(signal.SIGINT, interrupted)
results = []
child = None
def emit(value):
    try:
        print(json.dumps(value, indent=2), flush=True)
    except OSError:
        # Receipt/progress remains authoritative if the caller closes output.
        sys.stdout = open(os.devnull, 'w')
def save_progress(status, pid=None, stage=None):
    path = OWNED / (('cached' if cached else 'prebuild') + '-progress.json')
    data = {'schema':'hsm.private_candidate_build_progress.v1','status':status,'tree':EXPECTED,'source_root':str(CANDIDATE),'target':str(TARGET),'owned_cargo_pid':pid,'stage':stage,'abort':abort,'stages':results,'elapsed_seconds':round(time.monotonic()-started,2) if started is not None else 0,'available_bytes':available(),'cargo_launch_utc':started_utc,'deadline_utc':deadline_utc,'deadline_seconds':limit,'external_TMPDIR':env['TMPDIR']}
    path.write_text(json.dumps(data,indent=2)+'\n')
def join_owned():
    if child is not None and child.poll() is None:
        os.killpg(child.pid, signal.SIGTERM)
        try: child.wait(timeout=10)
        except subprocess.TimeoutExpired:
            os.killpg(child.pid, signal.SIGKILL); child.wait()
import atexit
def verify_saved_cache():
    subprocess.run([sys.executable, str(protection), '--verify'], check=True)
# LIFO: first join any owned compiler, then check preserved C7 backing.
atexit.register(verify_saved_cache)
atexit.register(join_owned)
save_progress('starting')
for index, command in enumerate(commands, 1):
    log = OWNED / (('cached' if cached else 'prebuild') + f'-{index}.log')
    with log.open('wb') as output:
        # A prelude may take time; a revoked release must not launch late.
        try:
            require_current_release()
        except (AssertionError, OSError, ValueError):
            abort = 'parent release revoked before Cargo launch'
            break
        if abort:
            break
        if started is None:
            started = time.monotonic()
            stamp = datetime.now(timezone.utc)
            started_utc = stamp.isoformat()
            deadline_utc = (stamp + timedelta(seconds=limit)).isoformat()
        child = subprocess.Popen(command, cwd=CANDIDATE, env=env, stdout=output, stderr=subprocess.STDOUT, start_new_session=True)
        save_progress('running', child.pid, index)
        emit({'pid':child.pid,'log':str(log),'tree':EXPECTED,'stage':index})
        while child.poll() is None:
            if available() < FLOOR: abort = 'disk floor'
            if time.monotonic() - started > limit: abort = 'owned build timeout'
            if abort:
                os.killpg(child.pid, signal.SIGTERM)
                try: child.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    os.killpg(child.pid,signal.SIGKILL); child.wait()
                break
            time.sleep(1)
        code = child.wait()
    results.append({'argv':command,'exit_code':code,'log':str(log)})
    if code or abort: break
assert tree() == EXPECTED
verify_saved_cache()
receipt = {'schema':'hsm.private_candidate_actual_build.v1','source_root':str(CANDIDATE),'tree':EXPECTED,'target':str(TARGET),'mode':'cached' if cached else 'prebuild','elapsed_seconds':round(time.monotonic()-started,2) if started is not None else 0,'abort':abort,'stages':results,'ambient_operating_credentials_inherited':False,'packages':PACKAGES,'cargo_launch_utc':started_utc,'deadline_utc':deadline_utc,'deadline_seconds':limit,'external_TMPDIR':env['TMPDIR']}
if not abort and len(results)==len(commands) and all(row['exit_code']==0 for row in results):
    receipt['binaries'] = {name:{'path':str(TARGET/'debug'/name),'bytes':(TARGET/'debug'/name).stat().st_size,'sha256':digest(TARGET/'debug'/name)} for name in PACKAGES.values()}
    receipt['status'] = 'passed'
else:
    receipt['status'] = 'failed'
(OWNED / (('cached' if cached else 'prebuild')+'-receipt.json')).write_text(json.dumps(receipt,indent=2)+'\n')
save_progress(receipt['status'])
emit(receipt)
raise SystemExit(0 if receipt['status']=='passed' else ((results[-1]['exit_code'] if results else 0) or 75))
