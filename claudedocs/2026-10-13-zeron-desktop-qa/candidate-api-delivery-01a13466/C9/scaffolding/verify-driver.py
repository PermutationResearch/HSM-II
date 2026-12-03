#!/usr/bin/env python3
"""Parent-release and immutable-input checks before standard PG verifier starts."""
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import time

OWNED = Path(__file__).resolve().parent
SOURCE = Path('/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5/checkout')
OUTPUT = Path('/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5')
TREE = 'b108ff48856cdc253a8b63774a7cf7fbe08f905b'
COMMIT = '8882846e1b279f7003ed923119984f1069cb9ba9'
BASE = '9ac1990911670f8e085c0340a42c848ada35e134'
MANIFEST_SHA = '6c0b3f243f40072645cc8f2de1a83f65b2a22495ba57781a51868232ef6834f2'
NODE = '/Users/cno/.nvm/versions/node/v24.21.0/bin/node'
argv = [NODE, str(OWNED/'framework/company-os-integrate.mjs'), 'verify', '--candidate', str(OUTPUT), '--checks', str(OWNED/'checks-C9.json')]
assert sys.argv[1:] in [[], ['--plan'], ['--check-only'], ['--self-test']]
mode = sys.argv[1:]
def validate_authority(raw, head, commit_tree, staged_tree, clean):
    assert hashlib.sha256(raw).hexdigest() == MANIFEST_SHA, 'candidate manifest differs from prepared C9'
    manifest = json.loads(raw)
    assert manifest['status'] == 'prepared' and manifest['tree'] == TREE and manifest['base'] == BASE
    assert head == BASE, 'candidate HEAD must remain reviewed C1 base'
    assert commit_tree == TREE, 'original C9 commit object differs'
    assert staged_tree == TREE, 'candidate staged tree differs'
    assert clean, 'working source differs from staged candidate'
    return manifest
if mode == ['--self-test']:
    raw = (OUTPUT/'candidate.json').read_bytes()
    validate_authority(raw, BASE, TREE, TREE, True)
    refused = []
    for label, args in [('manifest', (raw+b' ', BASE, TREE, TREE, True)), ('HEAD', (raw, COMMIT, TREE, TREE, True)), ('C9 object', (raw, BASE, BASE, TREE, True)), ('staged tree', (raw, BASE, TREE, BASE, True)), ('working source', (raw, BASE, TREE, TREE, False))]:
        try: validate_authority(*args)
        except AssertionError: refused.append(label)
        else: raise AssertionError('candidate authority refusal missing: '+label)
    print(json.dumps({'status':'passed','pure_candidate_authority_refusals':refused,'compiler_PG_started':False}))
    raise SystemExit(0)
if sys.argv[1:] == ['--plan']:
    print(json.dumps({'argv':argv,'tree':TREE,'before_any_PG':'parent release + immutable source/fixture/checks + candidate tree + no operating env + 2.5 GiB free'},indent=2)); raise SystemExit(0)
def require_current_runtime_release():
    release = json.loads((OWNED/'release.json').read_text())
    assert release.get('allowed') is True and release.get('tree') == TREE, 'C9 execution held; no PG started'
    assert release.get('PG_allowed') is True, 'C9 PG execution remains held until build joins and parent releases runtime'
if mode != ['--check-only']:
    require_current_runtime_release()
# Reboot removed the disposable source checkout. Bind the surviving candidate
# to the original reviewed C9 Git object and staged tree, with its intentional
# C1 base HEAD. These checks do not reprepare or accept shared floating source.
manifest = validate_authority((OUTPUT/'candidate.json').read_bytes(),
    subprocess.check_output(['git','rev-parse','HEAD'],cwd=SOURCE,text=True).strip(),
    subprocess.check_output(['git','rev-parse',COMMIT+'^{tree}'],cwd=SOURCE,text=True).strip(),
    subprocess.check_output(['git','write-tree'],cwd=SOURCE,text=True).strip(),
    subprocess.run(['git','diff','--quiet'],cwd=SOURCE).returncode == 0)
assert not (OUTPUT/'checkout/.env').exists() and not (OUTPUT/'checkout/.env').is_symlink()
for name, expected in json.loads((OWNED/'input-hashes.json').read_text()).items():
    assert hashlib.sha256((OWNED/name).read_bytes()).hexdigest() == expected, 'verification input changed: '+name
if mode == ['--check-only']:
    # Canonical assertion also validates all baseline/candidate migration bytes.
    code = "import {assertCandidate} from "+json.dumps((OWNED/'framework/company-os-integrate.mjs').as_uri())+"; import {readFileSync} from 'node:fs'; const out="+json.dumps(str(OUTPUT))+"; assertCandidate(out,JSON.parse(readFileSync(out+'/candidate.json','utf8')));"
    subprocess.run([NODE,'--input-type=module','-e',code],cwd=SOURCE,check=True)
    print(json.dumps({'status':'passed','tree':TREE,'source_authority':'surviving exact C9 object + C1 HEAD/staged candidate','compiler_PG_started':False}))
    raise SystemExit(0)
v = os.statvfs('/private/tmp'); assert v.f_bavail*v.f_frsize >= 2560*1024*1024
# The verifier creates, owns and cleans its private cluster. No operating DB,
# provider or credential environment is inherited into this driver.
keep = ('PATH','HOME','USER','LOGNAME','TMPDIR','LANG','LC_ALL','CARGO_HOME','RUSTUP_HOME','SDKROOT','MACOSX_DEPLOYMENT_TARGET','LIBRARY_PATH')
env = {k:os.environ[k] for k in keep if k in os.environ}
env['PATH'] = str(Path(NODE).parent) + ':' + env.get('PATH','')
current = None
cancelled = False
def cancel(number, frame):
    global cancelled
    cancelled = True
    if current is not None and current.poll() is None: os.killpg(current.pid, signal.SIGTERM)
signal.signal(signal.SIGTERM,cancel); signal.signal(signal.SIGINT,cancel)
require_current_runtime_release()
assert not cancelled, 'C9 verification cancelled before launch; no PG started'
current = subprocess.Popen(argv,cwd=SOURCE,env=env,start_new_session=True)
progress = {'schema':'hsm.private_candidate_runtime_driver.v1','pid':current.pid,'tree':TREE,'floor_bytes':2560*1024*1024,'status':'running','argv':argv,'ambient_operating_credentials_inherited':False}
(OWNED/'runtime-progress.json').write_text(json.dumps(progress,indent=2)+'\n')
print(json.dumps(progress),flush=True)
abort = None
try:
    while current.poll() is None:
        value = os.statvfs('/private/tmp')
        if value.f_bavail*value.f_frsize < 2560*1024*1024: abort='runtime disk floor'
        if cancelled: abort='owned runtime cancelled'
        if abort:
            os.killpg(current.pid,signal.SIGTERM)
            try: current.wait(timeout=60)
            except subprocess.TimeoutExpired:
                os.killpg(current.pid,signal.SIGKILL);current.wait()
            break
        time.sleep(1)
    code = current.wait()
finally:
    if current.poll() is None:
        os.killpg(current.pid,signal.SIGTERM)
        try:current.wait(timeout=60)
        except subprocess.TimeoutExpired:
            os.killpg(current.pid,signal.SIGKILL);current.wait()
progress.update(status='passed' if not code and not abort else 'failed',exit_code=code,abort=abort,owned_process_joined=True)
(OWNED/'runtime-progress.json').write_text(json.dumps(progress,indent=2)+'\n')
raise SystemExit(code or (130 if abort else 0))
