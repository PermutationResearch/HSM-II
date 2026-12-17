#!/usr/bin/env python3
"""Detach only selected candidate package output links, preserving C7 backing."""
import hashlib
import json
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile

OWNED = Path(__file__).resolve().parent
SOURCE = Path('/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5/checkout')
TARGET = SOURCE / 'target/company-os-commands'
TREE = 'b108ff48856cdc253a8b63774a7cf7fbe08f905b'
PREFIXES = ('libhyper_stigmergy-', 'hyper_stigmergy-', 'hsm_console-',
 'libcompany_os_command_runner-', 'company_os_command_runner-',
 'libcompany_os_provider_broker_cli-', 'company_os_provider_broker_cli-',
 'libcompany_os_credentials-', 'company_os_credentials-',
 'libcompany_os_provider_evidence_cli-', 'company_os_provider_evidence-',
 'desktop_agent_binding-')
TOP = ('hsm_console', 'company-os-command-runner', 'company-os-provider-broker-cli',
       'company-os-credentials', 'company-os-provider-evidence')
BACKING = ('/Volumes/HSMAuditBuildCache/zeron-approved-project-cache-01a13466/',
 '/Volumes/HSMAuditBuildCache/zeron-approved-candidate-executable-cache-01a13466/',
 '/Volumes/HSMAuditBuildCache/zeron-approved-candidate-remaining-cache-01a13466/',
 '/Volumes/HSMAuditBuildCache/zeron-approved-candidate-small-cache-01a13466/')

def fingerprint(path):
    before = path.stat()
    assert stat.S_ISREG(before.st_mode) and before.st_uid == os.getuid()
    h = hashlib.sha256()
    with path.open('rb') as stream:
        while chunk := stream.read(1024 * 1024): h.update(chunk)
    after = path.stat()
    assert (before.st_dev, before.st_ino, before.st_size, before.st_mtime_ns) == (after.st_dev, after.st_ino, after.st_size, after.st_mtime_ns), 'backing changed while hashing'
    return {'sha256':h.hexdigest(), 'bytes':after.st_size, 'uid':after.st_uid,
            'mode':stat.S_IMODE(after.st_mode), 'mtime_ns':after.st_mtime_ns}

def inventory(target):
    rows = []
    for parent in (target / 'debug', target / 'debug/deps'):
        assert parent.is_dir() and not parent.is_symlink()
        for path in sorted(parent.iterdir()):
            if path.is_symlink() and (path.name in TOP or path.name.startswith(PREFIXES)):
                rows.append({'path':str(path), 'link':os.readlink(path)})
    return rows

def detach(rows, allowed, before_unlink=None):
    # Hash every retained original before removing any link. A failed preflight
    # leaves the candidate unchanged. Retained external files are never opened
    # for writing, copied over, renamed, or deleted by this helper.
    checked = []
    for row in rows:
        backing = Path(row['link'])
        assert backing.is_absolute() and any(str(backing).startswith(p) for p in allowed), 'unexpected backing scope'
        assert not backing.is_symlink(), 'backing must be a regular independent file'
        checked.append({**row, **fingerprint(backing)})
    if before_unlink is not None:
        before_unlink(checked)
    for row in checked:
        local = Path(row['path'])
        assert local.is_symlink() and os.readlink(local) == row['link'], 'candidate output changed during preflight'
        local.unlink() # Only the local symbolic link; never the saved original.
    return checked

def verify(rows):
    for row in rows:
        expected = {k:row[k] for k in ('sha256','bytes','uid','mode','mtime_ns')}
        assert fingerprint(Path(row['link'])) == expected, 'saved C7 original changed'

def self_test():
    with tempfile.TemporaryDirectory(prefix='zeron-cache-guard-') as tmp:
        p = Path(tmp); (p/'target/debug/deps').mkdir(parents=True); (p/'saved').mkdir()
        backing = p/'saved/monolith.rlib'; backing.write_bytes(b'C7 recoverable original')
        local = p/'target/debug/deps/libhyper_stigmergy-fixture.rlib'; local.symlink_to(backing)
        vendor = p/'target/debug/deps/libvendor-fixture.rlib'; vendor.symlink_to(backing)
        rows = inventory(p/'target'); assert len(rows) == 1
        proof = detach(rows, (str(p/'saved')+'/',))
        local.write_bytes(b'C9 new output'); verify(proof)
        assert vendor.is_symlink() and backing.read_bytes() == b'C7 recoverable original'
        # An unexpected external scope is refused before unlinking anything.
        local.unlink(); local.symlink_to(backing)
        try: detach(inventory(p/'target'), ('/no-such-approved-backing/',))
        except AssertionError: pass
        else: raise AssertionError('unexpected backing accepted')
        assert local.is_symlink()
    print(json.dumps({'status':'passed','seam':'temporary filesystem only','new_output_preserves_saved_original':True,'unchanged_vendor_link_preserved':True,'unexpected_scope_refused':True}))

if __name__ == '__main__':
    assert sys.argv[1:] in [['--plan'], ['--detach'], ['--verify'], ['--self-test']]
    mode = sys.argv[1]
    if mode == '--self-test': self_test(); raise SystemExit(0)
    if mode == '--plan':
        print(json.dumps({'tree':TREE,'target':str(TARGET),'selected_package_output_links':inventory(TARGET),'mutation':False},indent=2)); raise SystemExit(0)
    release = json.loads((OWNED/'release.json').read_text())
    assert release.get('allowed') is True and release.get('tree') == TREE, 'C9 execution held'
    assert subprocess.check_output(['git','write-tree'],cwd=SOURCE,text=True).strip() == TREE
    assert TARGET.is_dir() and not TARGET.is_symlink()
    receipt = OWNED/'rebuild-cache-protection.json'
    if mode == '--detach':
        prior = json.loads(receipt.read_text()) if receipt.exists() else {'originals':[]}
        verify(prior['originals'])
        for name in TOP:
            top = TARGET/'debug'/name
            assert top.is_file() and not top.is_symlink(), 'top-level verified executable must stay internal'
        def journal(rows):
            originals = {row['link']:row for row in prior['originals']}
            originals.update({row['link']:row for row in rows})
            data = {'schema':'hsm.private_candidate_cache_protection.v1','tree':TREE,
              'local_output_links_selected_for_detach':rows,'originals':list(originals.values()),
              'external_originals_modified':False,'unchanged_dependency_links_modified':False}
            temporary = receipt.with_suffix('.tmp'); temporary.write_text(json.dumps(data,indent=2)+'\n'); temporary.replace(receipt)
        rows = detach(inventory(TARGET), BACKING, before_unlink=journal)
        verify(json.loads(receipt.read_text())['originals'])
        print(json.dumps({'status':'protected','links_detached':len(rows)}))
    else:
        assert receipt.exists(), 'missing prebuild protection receipt'
        verify(json.loads(receipt.read_text())['originals'])
        print(json.dumps({'status':'saved C7 backing verified unchanged'}))
