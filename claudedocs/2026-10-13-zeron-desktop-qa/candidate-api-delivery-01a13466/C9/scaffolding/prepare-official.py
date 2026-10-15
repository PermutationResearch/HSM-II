#!/usr/bin/env python3
"""Authorized metadata archive + canonical prepare only; no cache or runtime."""
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import time

OWNED = Path(__file__).resolve().parent
SOURCE = Path('/private/tmp/zeron-private-integration-source-01a13466')
OUTPUT = Path('/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5')
ARCHIVE = OUTPUT.with_name(OUTPUT.name+'.superseded-C7-586a7c7c')
NODE = '/Users/cno/.nvm/versions/node/v24.21.0/bin/node'
TREE = 'b108ff48856cdc253a8b63774a7cf7fbe08f905b'
FLOOR = 500*1024*1024
FRAMEWORK = OWNED/'framework/company-os-integrate.mjs'
assert hashlib.sha256(FRAMEWORK.read_bytes()).hexdigest() == '78a6429212117cd483cc89d4ace62c13e50af92113f35f0abcd0ecde5a28bc12'
plan = json.loads((OWNED/'reprepare-plan.json').read_text())
argv = [NODE,*plan['argv'][1:]]
assert argv[1] == str(FRAMEWORK) and argv[-1] == str(OUTPUT)
assert subprocess.check_output(['git','write-tree'],cwd=SOURCE,text=True).strip() == TREE
assert not subprocess.check_output(['git','status','--porcelain'],cwd=SOURCE,text=True).strip()
assert OUTPUT.is_dir() and not OUTPUT.is_symlink() and not ARCHIVE.exists()
assert not (OUTPUT/'checkout/.env').exists() and not (OUTPUT/'checkout/.env').is_symlink()
manifest_bytes = (OUTPUT/'candidate.json').read_bytes(); manifest = json.loads(manifest_bytes)
assert manifest['status']=='prepared' and manifest['tree']=='586a7c7c5b53ca9ec3781624b30b68c831702a0e'
check = "import {readFileSync} from 'node:fs'; import {assertCandidate} from "+json.dumps(FRAMEWORK.as_uri())+"; const out="+json.dumps(str(OUTPUT))+"; assertCandidate(out,JSON.parse(readFileSync(out+'/candidate.json','utf8')));"
subprocess.run([NODE,'--input-type=module','-e',check],check=True,cwd=SOURCE)
cache = OUTPUT/'checkout/target/company-os-commands'
assert cache.is_dir() and not cache.is_symlink()
cache_stat = cache.stat()
def available():
    v=os.statvfs('/private/tmp'); return v.f_bavail*v.f_frsize
def save(data):
    (OWNED/'official-prepare-progress.json').write_text(json.dumps(data,indent=2)+'\n')
assert available() >= FLOOR
before = {'schema':'hsm.private_candidate_C9_prepare.v1','status':'validated_before_archive','tree':TREE,'old_tree':manifest['tree'],'old_manifest_sha256':hashlib.sha256(manifest_bytes).hexdigest(),'old_output':str(OUTPUT),'archive_output':str(ARCHIVE),'old_cache_path':str(cache),'old_cache_inode':cache_stat.st_ino,'old_cache_device':cache_stat.st_dev,'available_bytes_before':available(),'cache_bytes_modified':False,'cache_restored':False,'compiler_PG_or_operating_mutations':False,'argv':argv}
(OWNED/'C7-manifest-before-C9.json').write_bytes(manifest_bytes)
save(before)
# A same-filesystem directory metadata rename retains every original file and
# cache inode. Nothing in the saved cache is opened for writing or copied.
OUTPUT.rename(ARCHIVE)
archived_cache = ARCHIVE/'checkout/target/company-os-commands'
assert archived_cache.stat().st_ino == cache_stat.st_ino and archived_cache.stat().st_dev == cache_stat.st_dev
assert (ARCHIVE/'candidate.json').read_bytes() == manifest_bytes
before['status']='archived_C7_untouched';before['archived_cache_path']=str(archived_cache);save(before)
env={k:os.environ[k] for k in ('PATH','HOME','USER','LOGNAME','TMPDIR','LANG','LC_ALL') if k in os.environ}
env['PATH']=str(Path(NODE).parent)+':'+env.get('PATH','')
started=time.monotonic();abort=None;child=None

def cancel(number,frame):
    global abort
    abort='prepare cancelled'
signal.signal(signal.SIGTERM,cancel);signal.signal(signal.SIGINT,cancel)
try:
    with (OWNED/'official-prepare.log').open('wb') as log:
        child=subprocess.Popen(argv,cwd=SOURCE,env=env,stdout=log,stderr=subprocess.STDOUT,start_new_session=True)
        before.update(status='preparing',owned_prepare_pid=child.pid);save(before)
        while child.poll() is None:
            if available()<FLOOR:abort='disk floor'
            if time.monotonic()-started>900:abort='prepare timeout'
            if abort:
                os.killpg(child.pid,signal.SIGTERM)
                try:child.wait(timeout=10)
                except subprocess.TimeoutExpired:os.killpg(child.pid,signal.SIGKILL);child.wait()
                break
            time.sleep(1)
        code=child.wait()
    before.update(status='prepare_failed' if code or abort else 'prepared',exit_code=code,abort=abort,elapsed_seconds=round(time.monotonic()-started,2),available_bytes_after=available())
    if not code and not abort:
        final=json.loads((OUTPUT/'candidate.json').read_text())
        assert final['status']=='prepared' and final['tree']==TREE
        assert len(final['baseline'])==493 and len(final['migrations'])==494
        assert final['baseline']==manifest['baseline'] and final['migrations']==manifest['migrations']
        assert final['added_migrations']==['20261013110000__desktop_ui_state_recovery.sql']
        assert not (OUTPUT/'checkout/target/company-os-commands').exists(), 'cache restoration not authorized yet'
        assert archived_cache.stat().st_ino==cache_stat.st_ino
        assert (ARCHIVE/'candidate.json').read_bytes()==manifest_bytes
        before.update(new_source_root=str(OUTPUT/'checkout'),new_manifest_sha256=hashlib.sha256((OUTPUT/'candidate.json').read_bytes()).hexdigest(),baseline_count=493,migration_count=494,migration_bytes_identical_to_C7=True,archived_cache_inode_preserved=True)
    save(before);(OWNED/'official-prepare-receipt.json').write_text(json.dumps(before,indent=2)+'\n')
    print(json.dumps(before,indent=2))
    raise SystemExit(0 if before['status']=='prepared' else 75)
finally:
    if child is not None and child.poll() is None:
        os.killpg(child.pid,signal.SIGTERM)
        try:child.wait(timeout=10)
        except subprocess.TimeoutExpired:os.killpg(child.pid,signal.SIGKILL);child.wait()
