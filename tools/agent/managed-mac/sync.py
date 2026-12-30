"""Apply the local DNS-independent guard to managed agent installs and updates."""
from pathlib import Path
import os, re, shlex, sys, tempfile, subprocess, fcntl, stat

BASE = Path(__file__).resolve().parent
HOME = Path.home()
VERSIONS = HOME/'Library/Application Support/Tern/omp/versions'
AGENTS = HOME/'.local/bin'
NATIVE = BASE/'originals'
LABEL = 'local.omp-blood-privacy'
PLIST = HOME/'Library/LaunchAgents'/(LABEL+'.plist')


def targets():
    for file in VERSIONS.iterdir():
        if re.fullmatch(r'[0-9]+\.[0-9]+\.[0-9]+', file.name):
            yield file, 'omp-'+file.name
    for name in ['blood-agent', 'code-agent']:
        yield AGENTS/name, name


def wrapper(app):
    return ('#!/bin/sh\n# OMP and Blood network guard\nexec /usr/bin/python3 -I '+
            shlex.quote(str(BASE/'guard.py'))+' '+app+' "$@"\n').encode()


def copy_image(src, dst, mode):
    # APFS clone keeps the original bytes and signature intact.
    with tempfile.TemporaryDirectory(dir=dst.parent) as temp:
        copy = Path(temp)/'image'
        subprocess.run(['/bin/cp','-c',str(src),str(copy)],check=True)
        copy.chmod(mode)
        os.replace(copy,dst)


def sync(path,app,restore=False):
    if path.is_symlink() or not path.is_file():
        return
    src=path.stat()
    data=wrapper(app)
    native=NATIVE/app
    with path.open('rb') as f:
        head=f.read(len(data)+1)
    if head==data:
        if restore:
            copy_image(native,path,0o755)
            print('Restored',app)
        return
    if restore or head[:4] not in [b'\xcf\xfa\xed\xfe',b'\xca\xfe\xba\xbe',b'\xca\xfe\xba\xbf']:
        return
    if not src.st_mode & stat.S_IXUSR:
        return
    copy_image(path,native,0o600)
    if path.stat().st_mtime_ns!=src.st_mtime_ns:
        raise RuntimeError('Agent changed during installation. Retry.')
    with tempfile.NamedTemporaryFile(dir=path.parent,delete=False) as f:
        f.write(data)
        os.fchmod(f.fileno(),0o755)
    os.replace(f.name,path)
    print('Protected',app,flush=True)


if __name__=='__main__':
    restore=sys.argv[1:]==['--restore']
    if restore and PLIST.exists():
        raise SystemExit('Unload and move the LaunchAgent plist first.')
    with (BASE/'update.lock').open('a') as lock:
        fcntl.flock(lock,fcntl.LOCK_EX)
        for path,app in targets():
            sync(path,app,restore)
