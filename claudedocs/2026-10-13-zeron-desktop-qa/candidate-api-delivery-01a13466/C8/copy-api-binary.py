#!/usr/bin/env python3
"""Make the fixture-only independent copy of a proven candidate executable."""
import ctypes
import hashlib
import json
import os
from pathlib import Path
import stat
import sys
import uuid

OWNED = Path('/private/tmp/zeron-candidate-api-acceptance-01a13466/C8-scaffolding')
ROOT = Path('/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5/checkout')

# Explicit parent release is required before build or runtime execution.
release = json.loads((OWNED / 'release.json').read_text())
assert release.get('allowed') is True and release.get('tree') == '83354a87855b9d3bcd562a200e237101bb899373', 'C8 execution remains held'
assert sys.argv[1:] in [['prebuild'], ['cached']]
receipt = json.loads((OWNED / (sys.argv[1] + '-receipt.json')).read_text())
candidate = json.loads((ROOT.parent / 'candidate.json').read_text())
assert receipt['status'] == 'passed'
assert receipt['tree'] == candidate['tree']
assert receipt['source_root'] == str(ROOT)
assert receipt['target'] == str(ROOT / 'target/company-os-commands')
entry = receipt['binaries']['hsm_console']
source = Path(entry['path'])
assert source == ROOT / 'target/company-os-commands/debug/hsm_console'
assert source.is_file() and not source.is_symlink()
before = source.stat()
assert before.st_uid == os.getuid()
def digest(path):
    value = hashlib.sha256()
    with path.open('rb') as stream:
        while part := stream.read(1024 * 1024): value.update(part)
    return value.hexdigest()
assert before.st_size == entry['bytes'] and digest(source) == entry['sha256']
directory = OWNED / 'bin'
directory.mkdir(mode=0o700, exist_ok=True)
destination = directory / 'hsm_console'
if destination.exists():
    assert not destination.is_symlink() and digest(destination) == entry['sha256'], 'refuse a different existing fixture executable'
    reused = True
else:
    temporary = directory / ('hsm_console.owned-' + uuid.uuid4().hex)
    clone = ctypes.CDLL(None, use_errno=True).clonefile
    clone.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_int]
    clone.restype = ctypes.c_int
    try:
        if clone(os.fsencode(source), os.fsencode(temporary), 0):
            number = ctypes.get_errno()
            raise OSError(number, os.strerror(number), str(source))
        assert digest(temporary) == entry['sha256']
        after = source.stat()
        assert (before.st_ino, before.st_size, before.st_mtime_ns) == (after.st_ino, after.st_size, after.st_mtime_ns)
        assert temporary.stat().st_nlink == 1 and temporary.stat().st_ino != before.st_ino
        os.replace(temporary, destination)
    finally:
        if temporary.exists(): temporary.unlink()
    reused = False
assert os.access(destination, os.X_OK)
assert digest(destination) == entry['sha256']
report = {'schema':'hsm.private_candidate_fixture_binary.v1','tree':candidate['tree'],'source_root':str(ROOT),'source':str(source),'destination':str(destination),'sha256':entry['sha256'],'bytes':entry['bytes'],'method':'independent APFS clonefile, no copy fallback','reused_identical_copy':reused,'production_promoted':False}
(OWNED / 'fixture-binary.json').write_text(json.dumps(report,indent=2)+'\n')
print(json.dumps(report,indent=2))
