#!/usr/bin/env python3
"""Warm C7 typed wrappers only; does not establish full API acceptance."""
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import time

CANDIDATE = Path('/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5/checkout')
TARGET = CANDIDATE / 'target/company-os-commands'
OWNED = Path('/private/tmp/zeron-candidate-api-acceptance-01a13466')
EXPECTED = '586a7c7c5b53ca9ec3781624b30b68c831702a0e'
FLOOR = 500 * 1024 * 1024
PACKAGES = {'company-os-command-runner':'company-os-command-runner', 'company-os-provider-broker-cli':'company-os-provider-broker-cli', 'company-os-credentials':'company-os-credentials', 'company-os-provider-evidence-cli':'company-os-provider-evidence'}
assert sys.argv[1:] in [[], ['--cached'], ['--plan']]
cached = sys.argv[1:] == ['--cached']
commands = [['cargo', '+1.97.0', 'build', '--locked', '--offline']]
for package, binary in PACKAGES.items():
    commands[0] += ['-p', package, '--bin', binary]
commands += [['cargo', '+1.97.0', 'test', '--locked', '--offline', '-p', 'company-os-credentials', '--test', 'desktop_agent_binding', '--no-run']]
if sys.argv[1:] == ['--plan']:
    print(json.dumps({'source_root':str(CANDIDATE), 'tree':EXPECTED, 'target':str(TARGET), 'commands':commands, 'floor_bytes':FLOOR}, indent=2))
    raise SystemExit(0)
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
allowed = ['PATH','HOME','USER','LOGNAME','TMPDIR','LANG','LC_ALL','SYSTEMROOT','CARGO_HOME','RUSTUP_HOME','SDKROOT','MACOSX_DEPLOYMENT_TARGET','LIBRARY_PATH']
env = {name:os.environ[name] for name in allowed if name in os.environ}
env.update(CARGO_TARGET_DIR=str(TARGET), CARGO_PROFILE_DEV_DEBUG='0', CARGO_PROFILE_TEST_DEBUG='0', CARGO_INCREMENTAL='0', CARGO_BUILD_JOBS='1', RUSTC_WRAPPER='', RUSTC_WORKSPACE_WRAPPER='', CARGO_BUILD_RUSTC_WRAPPER='', CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER='', HSM_COMPANY_OS_IGNORE_ENV_FILES='1', RUSTUP_AUTO_INSTALL='0')
started = time.monotonic()
limit = 480 if cached else 2700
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
    path = OWNED / (('typed-cached' if cached else 'typed-prebuild') + '-progress.json')
    data = {'schema':'hsm.private_candidate_build_progress.v1','status':status,'tree':EXPECTED,'source_root':str(CANDIDATE),'target':str(TARGET),'owned_cargo_pid':pid,'stage':stage,'abort':abort,'stages':results,'elapsed_seconds':round(time.monotonic()-started,2),'available_bytes':available()}
    path.write_text(json.dumps(data,indent=2)+'\n')
def join_owned():
    if child is not None and child.poll() is None:
        os.killpg(child.pid, signal.SIGTERM)
        try: child.wait(timeout=10)
        except subprocess.TimeoutExpired:
            os.killpg(child.pid, signal.SIGKILL); child.wait()
import atexit
atexit.register(join_owned)
save_progress('starting')
for index, command in enumerate(commands, 1):
    log = OWNED / (('typed-cached' if cached else 'typed-prebuild') + f'-{index}.log')
    with log.open('wb') as output:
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
receipt = {'schema':'hsm.private_candidate_typed_wrappers_build.v1','source_root':str(CANDIDATE),'tree':EXPECTED,'target':str(TARGET),'mode':'cached' if cached else 'prebuild','elapsed_seconds':round(time.monotonic()-started,2),'abort':abort,'stages':results,'ambient_operating_credentials_inherited':False,'packages':PACKAGES}
if not abort and len(results)==len(commands) and all(row['exit_code']==0 for row in results):
    receipt['binaries'] = {name:{'path':str(TARGET/'debug'/name),'bytes':(TARGET/'debug'/name).stat().st_size,'sha256':digest(TARGET/'debug'/name)} for name in PACKAGES.values()}
    receipt['status'] = 'passed'
else:
    receipt['status'] = 'failed'
(OWNED / (('typed-cached' if cached else 'typed-prebuild')+'-receipt.json')).write_text(json.dumps(receipt,indent=2)+'\n')
save_progress(receipt['status'])
emit(receipt)
raise SystemExit(0 if receipt['status']=='passed' else (results[-1]['exit_code'] or 75))
