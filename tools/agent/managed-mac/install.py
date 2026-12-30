"""Install a built guard over the present one: install.py STAGING [GUARD_FOLDER]

Keeps the replaced files in backup-*/ of the guard folder. Open sessions go on
with what they started. Terminals saved the paths in engine/versions, so those
become launchers, and the omp images move to engine/images/versions.
"""
import os
from pathlib import Path
import re
import shlex
import shutil
import sys
import tempfile

HERE = Path(__file__).resolve().parent


def place(data, target, mode):
    fd, temp = tempfile.mkstemp(dir=target.parent)
    with os.fdopen(fd, "wb") as f:
        f.write(data)
        os.fchmod(f.fileno(), mode)
    os.replace(temp, target)


def install(staging, base):
    new = {"shop.sb": 0o600, "shop.py": 0o600, "guard.py": 0o600, "launch": 0o700}
    data = {n: ((HERE if n == "guard.py" else staging) / n).read_bytes() for n in new}
    backup = Path(tempfile.mkdtemp(prefix="backup-daemon.", dir=base))
    for name in new:
        shutil.copy2(base / name, backup / name)
    # launch checks the hash of guard.py, so it goes last.
    for name, mode in new.items():
        place(data[name], base / name, mode)
    images = base / "engine/images/versions"
    images.mkdir(mode=0o700, parents=True, exist_ok=True)
    place(b'{"manager":"tern","name":"Tern"}', images.parent / "manager.json", 0o600)
    for old in sorted((base / "engine/versions").iterdir()):
        with old.open("rb") as f:
            image = f.read(4) == b"\xcf\xfa\xed\xfe"
        if not image or not re.fullmatch(r"omp-[0-9.]+", old.name):
            continue
        # A second name first, so that the path never goes missing.
        if not (images / old.name).exists():
            os.link(old, images / old.name)
        place(f'#!/bin/sh\n# OMP and Blood network guard\nexec /usr/bin/python3 -I {shlex.quote(str(base / "guard.py"))} {old.name} "$@"\n'.encode(), old, 0o700)
    print(backup)


if __name__ == "__main__":
    install(Path(sys.argv[1]), Path(sys.argv[2]) if len(sys.argv) > 2 else Path.home() / ".local/share/omp-blood-privacy")
