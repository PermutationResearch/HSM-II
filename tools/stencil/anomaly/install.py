"""Install the same verified build behind both existing Mac privacy launchers."""
from pathlib import Path
import argparse
import fcntl
import hashlib
import os
import subprocess as sp
import tempfile

HOME = Path.home()
GUARD = HOME / ".local/share/omp-blood-privacy"
ORIGINALS = GUARD / "originals"
NAMES = ("blood-agent", "code-agent")


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for data in iter(lambda: f.read(1024 * 1024), b""):
            h.update(data)
    return h.hexdigest()


def check(test, reason):
    if not test:
        raise RuntimeError(reason)


def clone(src, dst):
    check(not dst.exists() and not dst.is_symlink(), "staging path already exists")
    sp.run(["/bin/cp", "-cp", src, dst], check=True)
    dst.chmod(0o600)
    check(digest(src) == digest(dst), "clone mismatch")


def verify(name, expected, scratch):
    wrapper = HOME / ".local/bin" / name
    check(("omp-blood-privacy/launch " + name) in wrapper.read_text(), "unexpected launcher")
    env = {"HOME": str(scratch), "PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "TMPDIR": "/tmp",
           "LANG": "en_US.UTF-8", "SHELL": "/bin/sh", "AGENT_KEYCHAIN": "/usr/bin/false"}
    sp.run([wrapper, "chat", "--help"], cwd=scratch, env=env, check=True, timeout=60,
           stdin=sp.DEVNULL, stdout=sp.DEVNULL)
    for p in (ORIGINALS / name, GUARD / "engine" / name):
        check(digest(p) == expected, "managed original and launch image differ for " + name)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("candidate", type=Path, help="verified image on the same APFS volume")
    parser.add_argument("sha256")
    parser.add_argument("previous_blood")
    parser.add_argument("previous_code")
    args = parser.parse_args()
    expected = dict(zip(NAMES, [args.previous_blood, args.previous_code]))
    os.umask(0o077)
    with (GUARD / "update.lock").open("r+") as lock, tempfile.TemporaryDirectory() as temp:
        fcntl.flock(lock, fcntl.LOCK_EX)
        check(digest(args.candidate) == args.sha256, "candidate changed")
        sp.run(["/usr/bin/codesign", "--verify", "--strict", args.candidate], check=True)
        for name in NAMES:
            check(digest(ORIGINALS / name) == expected[name], name + " changed, review new version first")
            verify(name, expected[name], Path(temp))
        backups = HOME / "Library/Application Support/Blood Terminal/Backups"
        backups.mkdir(mode=0o700, exist_ok=True, parents=True)
        saved = Path(tempfile.mkdtemp(prefix="native-roam-web.", dir=backups))
        print("Backup", saved, flush=True)
        for name in NAMES:
            clone(ORIGINALS / name, saved / name)
            clone(args.candidate, saved / (name + ".next"))
        changed = []
        try:
            for name in NAMES:
                check(digest(ORIGINALS / name) == expected[name], "unexpected concurrent update")
                os.replace(saved / (name + ".next"), ORIGINALS / name)
                changed.append(name)
            for name in NAMES:
                verify(name, args.sha256, Path(temp))
        except BaseException:
            for name in changed:
                if digest(ORIGINALS / name) == args.sha256:
                    clone(saved / name, saved / (name + ".restore"))
                    os.replace(saved / (name + ".restore"), ORIGINALS / name)
            for name in changed:
                verify(name, expected[name], Path(temp))
            raise
        print("Verified both launchers", args.sha256)


if __name__ == "__main__":
    main()

