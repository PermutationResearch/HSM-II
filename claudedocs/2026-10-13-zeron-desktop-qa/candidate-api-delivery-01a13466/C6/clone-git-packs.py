#!/usr/bin/env python3
"""COW-replace only byte-identical packs in our fresh candidate clone."""
import ctypes
import hashlib
import json
import os
from pathlib import Path
import stat
import subprocess
import uuid

CHECKOUT = Path('/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5/checkout')
SOURCE = Path('/Users/cno/hyper-stigmergic-morphogenesisII/.git/objects/pack')
DEST = CHECKOUT / '.git/objects/pack'
RECEIPT = Path('/private/tmp/zeron-candidate-api-acceptance-01a13466/git-pack-clone.json')
EXPECTED = '7620e8469fc9065148b8fd8d8dab3a0601d2383a'

def git(*args):
    return subprocess.check_output(['git', *args], cwd=CHECKOUT, text=True).strip()

def digest(path):
    value = hashlib.sha256()
    with path.open('rb') as stream:
        while part := stream.read(1024 * 1024):
            value.update(part)
    return value.hexdigest()

def identity(path):
    value = path.lstat()
    assert stat.S_ISREG(value.st_mode) and value.st_uid == os.getuid()
    return value.st_dev, value.st_ino, value.st_size, value.st_mtime_ns

assert git('write-tree') == EXPECTED
assert git('rev-parse', '--git-common-dir') == '.git'
subprocess.run(['git', 'diff', '--quiet'], cwd=CHECKOUT, check=True)
clone = ctypes.CDLL(None, use_errno=True).clonefile
clone.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_int]
clone.restype = ctypes.c_int
rows = []
for target in sorted(DEST.glob('*.pack')):
    original = SOURCE / target.name
    if not original.is_file() or original.is_symlink():
        rows.append({'name': target.name, 'status': 'unchanged_no_exact_counterpart'})
        continue
    before = identity(original)
    target_before = identity(target)
    if before[2] != target_before[2]:
        rows.append({'name': target.name, 'status': 'unchanged_different_size'})
        continue
    candidate_hash = digest(target)
    source_hash = digest(original)
    if candidate_hash != source_hash:
        rows.append({'name': target.name, 'status': 'unchanged_different_bytes'})
        continue
    assert identity(original) == before and identity(target) == target_before
    temporary = target.with_name(target.name + '.owned-cow-' + uuid.uuid4().hex)
    try:
        if clone(os.fsencode(original), os.fsencode(temporary), 0):
            number = ctypes.get_errno()
            raise OSError(number, os.strerror(number), str(original))
        info = target.lstat()
        os.chmod(temporary, stat.S_IMODE(info.st_mode))
        os.utime(temporary, ns=(info.st_atime_ns, info.st_mtime_ns))
        assert digest(temporary) == candidate_hash
        assert identity(original) == before and digest(original) == source_hash
        assert identity(original) == before and identity(target) == target_before
        assert temporary.lstat().st_nlink == 1
        assert temporary.lstat().st_ino != original.lstat().st_ino
        os.replace(temporary, target)
        assert digest(target) == candidate_hash
        assert not target.is_symlink() and target.lstat().st_nlink == 1
        rows.append({'name': target.name, 'status': 'independent_clone', 'bytes': info.st_size, 'sha256': candidate_hash})
    finally:
        if temporary.exists():
            temporary.unlink()
assert git('write-tree') == EXPECTED
for ref in [EXPECTED, '9ac1990911670f8e085c0340a42c848ada35e134', '0b6d806fce6c3661063de6fa250b6c2b306a4565']:
    subprocess.run(['git', 'cat-file', '-e', ref + '^{tree}'], cwd=CHECKOUT, check=True)
subprocess.run(['git', 'fsck', '--connectivity-only', '--no-dangling'], cwd=CHECKOUT, check=True)
receipt = {'schema': 'hsm.owned_candidate_git_pack_clone.v1', 'candidate_tree': EXPECTED, 'source_read_only': str(SOURCE), 'destination': str(DEST), 'method': 'SHA256 verified clonefile independent copy, no fallback', 'source_preserved': True, 'tree_unchanged': True, 'connectivity_check': 'passed', 'rows': rows}
RECEIPT.write_text(json.dumps(receipt, indent=2) + '\n')
print(json.dumps({'cloned': sum(row['status'] == 'independent_clone' for row in rows), 'logical_bytes': sum(row.get('bytes', 0) for row in rows), 'tree': EXPECTED, 'receipt': str(RECEIPT)}))
