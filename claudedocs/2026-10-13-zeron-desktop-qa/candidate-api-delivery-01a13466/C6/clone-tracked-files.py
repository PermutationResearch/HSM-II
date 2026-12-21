#!/usr/bin/env python3
"""Independently COW only exact matching tracked candidate file bytes."""
import ctypes
import hashlib
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import uuid

SOURCE = Path('/private/tmp/zeron-private-integration-source-01a13466')
TARGET = Path('/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5/checkout')
OWNED = Path('/private/tmp/zeron-candidate-api-acceptance-01a13466')
assert len(sys.argv) == 2 and len(sys.argv[1]) == 40
expected_source = sys.argv[1]
env = {**os.environ, 'GIT_OPTIONAL_LOCKS':'0'}
def git(root, *args):
    return subprocess.check_output(['git',*args],cwd=root,env=env).decode().strip()
def digest(path):
    value=hashlib.sha256()
    with path.open('rb') as stream:
        while part:=stream.read(1024*1024): value.update(part)
    return value.hexdigest()
def identity(path):
    value=path.lstat()
    assert stat.S_ISREG(value.st_mode) and value.st_uid==os.getuid()
    return value.st_dev,value.st_ino,value.st_size,value.st_mtime_ns
assert not git(SOURCE,'status','--porcelain'), 'source must be clean and frozen'
assert git(SOURCE,'rev-parse','HEAD^{tree}')==expected_source
manifest=json.loads((TARGET.parent/'candidate.json').read_text())
assert manifest['status']=='prepared'
expected_target=manifest['tree']
assert git(TARGET,'write-tree')==expected_target
subprocess.run(['git','diff','--quiet'],cwd=TARGET,env=env,check=True)
clone=ctypes.CDLL(None,use_errno=True).clonefile
clone.argtypes=[ctypes.c_char_p,ctypes.c_char_p,ctypes.c_int]
clone.restype=ctypes.c_int
listing=subprocess.check_output(['git','ls-files','--stage','-z'],cwd=TARGET,env=env).split(b'\0')
rows=[]
for record in listing:
    if not record: continue
    metadata,rawpath=record.split(b'\t',1)
    mode,object_id,stage=metadata.decode().split()
    if mode not in ['100644','100755'] or stage!='0': continue
    relative=Path(os.fsdecode(rawpath))
    assert not relative.is_absolute() and '..' not in relative.parts and '.git' not in relative.parts
    original=SOURCE/relative
    candidate=TARGET/relative
    if not original.is_file() or original.is_symlink() or not candidate.is_file() or candidate.is_symlink():
        rows.append({'path':str(relative),'status':'unchanged_non_regular'})
        continue
    source_before=identity(original)
    target_before=identity(candidate)
    if source_before[2]!=target_before[2]:
        rows.append({'path':str(relative),'status':'unchanged_different_size'})
        continue
    candidate_hash=digest(candidate)
    source_hash=digest(original)
    if candidate_hash!=source_hash:
        rows.append({'path':str(relative),'status':'unchanged_different_bytes'})
        continue
    assert identity(original)==source_before and identity(candidate)==target_before
    temporary=candidate.with_name(candidate.name+'.owned-cow-'+uuid.uuid4().hex)
    try:
        if clone(os.fsencode(original),os.fsencode(temporary),0):
            number=ctypes.get_errno()
            raise OSError(number,os.strerror(number),str(original))
        info=candidate.lstat()
        os.chmod(temporary,stat.S_IMODE(info.st_mode))
        os.utime(temporary,ns=(info.st_atime_ns,info.st_mtime_ns))
        assert digest(temporary)==candidate_hash
        assert identity(original)==source_before and digest(original)==source_hash
        assert identity(original)==source_before and identity(candidate)==target_before
        assert temporary.stat().st_nlink==1 and temporary.stat().st_ino!=source_before[1]
        os.replace(temporary,candidate)
        assert digest(candidate)==candidate_hash
        rows.append({'path':str(relative),'status':'independent_clone','bytes':info.st_size,'sha256':candidate_hash})
    finally:
        if temporary.exists(): temporary.unlink()
assert not git(SOURCE,'status','--porcelain') and git(SOURCE,'rev-parse','HEAD^{tree}')==expected_source
assert git(TARGET,'write-tree')==expected_target
subprocess.run(['git','diff','--quiet'],cwd=TARGET,env=env,check=True)
report={'schema':'hsm.owned_candidate_tracked_file_clone.v1','source':str(SOURCE),'source_tree':expected_source,'target':str(TARGET),'target_tree':expected_target,'method':'exact SHA256 clonefile independent copy, no fallback','source_unchanged':True,'target_tree_unchanged':True,'excluded':'Git metadata, nonregular files, submodules, ignored/untracked/generated files, differing bytes','rows':rows}
receipt=OWNED/('tracked-file-clone-'+expected_target[:12]+'.json')
receipt.write_text(json.dumps(report,indent=2)+'\n')
print(json.dumps({'receipt':str(receipt),'cloned':sum(row['status']=='independent_clone' for row in rows),'logical_bytes':sum(row.get('bytes',0) for row in rows),'source_tree':expected_source,'target_tree':expected_target}))
