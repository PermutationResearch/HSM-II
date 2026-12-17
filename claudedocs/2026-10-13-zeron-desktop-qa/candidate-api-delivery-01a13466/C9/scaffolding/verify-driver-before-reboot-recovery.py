#!/usr/bin/env python3
"""Parent-release and immutable-input checks before standard PG verifier starts."""
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys

OWNED = Path(__file__).resolve().parent
SOURCE = Path('/private/tmp/zeron-private-integration-source-01a13466')
OUTPUT = Path('/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5')
TREE = 'b108ff48856cdc253a8b63774a7cf7fbe08f905b'
COMMIT = '8882846e1b279f7003ed923119984f1069cb9ba9'
NODE = '/Users/cno/.nvm/versions/node/v24.21.0/bin/node'
argv = [NODE, str(OWNED/'framework/company-os-integrate.mjs'), 'verify', '--candidate', str(OUTPUT), '--checks', str(OWNED/'checks-C9.json')]
assert sys.argv[1:] in [[], ['--plan']]
if sys.argv[1:] == ['--plan']:
    print(json.dumps({'argv':argv,'tree':TREE,'before_any_PG':'parent release + immutable source/fixture/checks + candidate tree + no operating env + 800 MiB free'},indent=2)); raise SystemExit(0)
release = json.loads((OWNED/'release.json').read_text())
assert release.get('allowed') is True and release.get('tree') == TREE, 'C9 execution held; no PG started'
assert subprocess.check_output(['git','rev-parse','HEAD'],cwd=SOURCE,text=True).strip() == COMMIT
assert subprocess.check_output(['git','write-tree'],cwd=SOURCE,text=True).strip() == TREE
subprocess.run(['git','diff','--quiet'],cwd=SOURCE,check=True)
manifest = json.loads((OUTPUT/'candidate.json').read_text())
assert manifest['status'] == 'prepared' and manifest['tree'] == TREE
assert subprocess.check_output(['git','write-tree'],cwd=OUTPUT/'checkout',text=True).strip() == TREE
assert not (OUTPUT/'checkout/.env').exists() and not (OUTPUT/'checkout/.env').is_symlink()
for name, expected in json.loads((OWNED/'input-hashes.json').read_text()).items():
    assert hashlib.sha256((OWNED/name).read_bytes()).hexdigest() == expected, 'verification input changed: '+name
v = os.statvfs('/private/tmp'); assert v.f_bavail*v.f_frsize >= 800*1024*1024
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
    if current is not None and current.poll() is None: current.send_signal(signal.SIGTERM)
signal.signal(signal.SIGTERM,cancel); signal.signal(signal.SIGINT,cancel)
current = subprocess.Popen(argv,cwd=SOURCE,env=env)
try: code = current.wait()
finally:
    if current.poll() is None: current.terminate(); current.wait()
raise SystemExit(code or (130 if cancelled else 0))
