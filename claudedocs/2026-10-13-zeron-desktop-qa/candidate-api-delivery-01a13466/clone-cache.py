#!/usr/bin/env python3
"""Clone the owned inactive API cache with clonefile, never copy fallback."""
import ctypes
import json
import os
from pathlib import Path
import stat
import subprocess
import sys

SOURCE = Path('/private/tmp/zeron-candidate-api-target-01a13466')
OUT = Path('/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5')
DEST = OUT / 'checkout/target/company-os-commands'
OWNED = Path('/private/tmp/zeron-candidate-api-acceptance-01a13466')
FLOOR = 500 * 1024 * 1024

def available():
    value = os.statvfs('/private/tmp')
    return value.f_bavail * value.f_frsize

if sys.argv[1:] == ['--plan']:
    print(json.dumps({'source': str(SOURCE), 'destination': str(DEST), 'ordinary_copy_fallback': False, 'source_preserved': True}))
    raise SystemExit(0)
assert not sys.argv[1:]
manifest = json.loads((OUT / 'candidate.json').read_text())
assert manifest['status'] == 'prepared'
checkout = OUT / 'checkout'
def tree():
    return subprocess.check_output(['git', 'write-tree'], cwd=checkout, text=True).strip()
assert tree() == manifest['tree']
assert not DEST.exists() and not DEST.is_symlink(), 'refuse an existing destination'
assert SOURCE.is_dir() and not SOURCE.is_symlink()
assert available() >= FLOOR
clone = ctypes.CDLL(None, use_errno=True).clonefile
clone.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_int]
clone.restype = ctypes.c_int
count = {'files': 0, 'symlinks': 0, 'directories': 0, 'logical_bytes': 0}
DEST.parent.mkdir(parents=True, exist_ok=True)
DEST.mkdir(mode=0o700)
for directory, directories, files in os.walk(SOURCE, followlinks=False):
    relative = Path(directory).relative_to(SOURCE)
    target = DEST / relative
    for name in list(directories):
        path = Path(directory) / name
        item = target / name
        if path.is_symlink():
            item.symlink_to(os.readlink(path))
            directories.remove(name)
            count['symlinks'] += 1
        else:
            item.mkdir(mode=stat.S_IMODE(path.stat().st_mode))
            count['directories'] += 1
    for name in files:
        path = Path(directory) / name
        item = target / name
        info = path.lstat()
        assert info.st_uid == os.getuid(), 'refuse a foreign-owned cache file'
        if stat.S_ISLNK(info.st_mode):
            item.symlink_to(os.readlink(path))
            count['symlinks'] += 1
        else:
            assert stat.S_ISREG(info.st_mode), 'refuse non-regular cache entries'
            if clone(os.fsencode(path), os.fsencode(item), 0):
                number = ctypes.get_errno()
                raise OSError(number, os.strerror(number), str(path))
            count['files'] += 1
            count['logical_bytes'] += info.st_size
        if (count['files'] + count['symlinks']) % 32 == 0:
            assert available() >= FLOOR, 'disk floor reached; owned partial destination preserved'
assert tree() == manifest['tree']
receipt = {'schema': 'hsm.private_candidate_cache_clone.v1', 'source': str(SOURCE), 'destination': str(DEST), 'candidate_tree': manifest['tree'], 'method': 'clonefile without copy fallback', 'source_preserved': True, 'available_bytes': available(), **count}
(OWNED / 'cache-clone.json').write_text(json.dumps(receipt, indent=2) + '\n')
print(json.dumps(receipt, indent=2))
