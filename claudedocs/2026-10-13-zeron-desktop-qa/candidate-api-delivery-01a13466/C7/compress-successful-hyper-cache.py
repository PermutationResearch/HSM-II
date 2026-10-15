import hashlib
import json
import os
from pathlib import Path
import signal
import stat
import subprocess
import time


ROOT = Path('/Users/cno/.company-os-desktop/integration/zeron-admission-ui-01a13466-C5/checkout/target/company-os-commands/debug/deps')
RECEIPT = Path('/private/tmp/zeron-candidate-api-acceptance-01a13466/local-successful-hyper-cache-compression.json')


def digest(path):
    h = hashlib.sha256()
    with path.open('rb') as handle:
        for block in iter(lambda: handle.read(4 * 1024 * 1024), b''):
            h.update(block)
    return h.hexdigest()


def main():
    assert ROOT.resolve() == ROOT and ROOT.stat().st_uid == os.getuid()
    candidates = []
    for path in ROOT.iterdir():
        if not path.name.startswith('libhyper_stigmergy-'):
            continue
        info = path.lstat()
        if (path.suffix in ('.rmeta', '.rlib') and stat.S_ISREG(info.st_mode)
                and info.st_uid == os.getuid() and info.st_nlink == 1
                and not info.st_mode & 0o111 and info.st_size >= 1024 * 1024
                and not info.st_flags & stat.UF_COMPRESSED):
            original = Path('/Users/cno/hyper-stigmergic-morphogenesisII/target/company-os-commands/debug/deps') / path.name
            if original.is_file() and digest(original) == digest(path):
                continue
            candidates.append(path)
    candidates.sort(key=lambda path: path.stat().st_size, reverse=True)
    entries = []
    saved = 0
    for path in candidates:
        before = path.stat()
        original_hash = digest(path)
        temporary = path.with_name('.zeron-compressed-' + path.name)
        assert not temporary.exists()
        child = subprocess.Popen(
            ['/usr/bin/ditto', '--hfsCompression', str(path), str(temporary)],
            start_new_session=True,
        )
        try:
            code = child.wait(timeout=30)
        except subprocess.TimeoutExpired:
            os.killpg(child.pid, signal.SIGTERM)
            try:
                child.wait(timeout=5)
            except subprocess.TimeoutExpired:
                os.killpg(child.pid, signal.SIGKILL)
                child.wait()
            raise
        assert code == 0
        copied = temporary.stat()
        assert copied.st_uid == before.st_uid
        assert copied.st_size == before.st_size and digest(temporary) == original_hash
        assert copied.st_mtime_ns == before.st_mtime_ns
        assert stat.S_IMODE(copied.st_mode) == stat.S_IMODE(before.st_mode)
        assert path.stat().st_mtime_ns == before.st_mtime_ns and digest(path) == original_hash
        reclaimed = 0
        if copied.st_flags & stat.UF_COMPRESSED:
            os.replace(temporary, path)
            reclaimed = (before.st_blocks - copied.st_blocks) * 512
        else:
            temporary.unlink()
        saved += reclaimed
        entries.append({'path': str(path), 'sha256': original_hash,
                        'logical_bytes': before.st_size, 'physical_bytes_saved': reclaimed,
                        'mtime_and_mode_preserved': True})
        RECEIPT.write_text(json.dumps({'status': 'in_progress', 'entries': entries,
                                      'physical_bytes_saved': saved, 'external_transfer': False}, indent=2) + '\n')
        if len(entries) % 20 == 0:
            print(json.dumps({'completed': len(entries), 'total': len(candidates),
                              'physical_bytes_saved': saved}), flush=True)
    RECEIPT.write_text(json.dumps({'status': 'complete', 'entries': entries,
                                  'physical_bytes_saved': saved, 'external_transfer': False,
                                  'source_content_changed': False}, indent=2) + '\n')
    print(json.dumps({'status': 'complete', 'completed': len(entries),
                      'physical_bytes_saved': saved}), flush=True)


if __name__ == '__main__':
    main()
