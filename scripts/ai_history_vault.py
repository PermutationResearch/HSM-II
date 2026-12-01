#!/usr/bin/env python3
"""Keep every AI-assistant history file in one catalogued vault.

The vault is a directory on a mounted volume (an encrypted APFS disk image in
practice) marked by a `.ai-history-vault` file. Session files are copied in and
never moved or deleted. A copy counts only after it is read back and its
SHA-256 matches the source. CATALOG.json records each file's size, digest,
sources, and first and last event timestamps.

Placement never loses data. A source that is a longer version of the stored
file (transcripts only grow) replaces it, and a source that is a prefix of the
stored file is already contained. Any other difference is stored beside it as
`<name>.variant-<sha8><suffix>`.

Commands:
  init      create the layout and marker in an empty directory
  ingest    copy Claude Code or Codex sessions from a directory or tar into raw/
  add       copy a file or directory tree into a vault path (a tar is unpacked)
  adopt     catalog files a trusted writer already placed inside the vault
  snapshot  consistent copy of a live SQLite database into db-snapshots/
  capture   ingest the live Claude Code and Codex folders, snapshot changed Codex DBs.
            With --image, an unmounted vault is attached from its disk image first and
            detached after. Nothing is ever typed: with --passphrase-item NAME the passphrase
            is piped from that keychain entry straight into `diskutil image attach`; without
            it, hdiutil must find the passphrase in the keychain by itself.
            An image left attached with no volume mounted is detached and attached again.
            A lock left by a capture that is gone is cleared.
  verify    re-hash every catalogued file
"""

import argparse
import fcntl
import hashlib
import json
import os
import plistlib
import re
import socket
import sqlite3
import subprocess
import sys
import tarfile
import time
from datetime import datetime, timezone
from pathlib import Path, PurePosixPath
from urllib.parse import quote
from xml.parsers.expat import ExpatError

MARKER = ".ai-history-vault"
CATALOG = "CATALOG.json"
LOCK = ".capture.lock"
LOCK_MAX_AGE = 12 * 3600  # seconds; a capture takes minutes, so an older lock belongs to nothing still running
LAYOUT = ("raw/claude-code/projects", "raw/codex/sessions", "db-snapshots", "exports", "derived", "agent-me/receipts")
CODEX_ROLLOUT = re.compile(r"^rollout-(\d{4})-(\d{2})-(\d{2})T.*\.jsonl(?:\.zst)?$")  # Codex compresses older rollouts
TIMESTAMP = re.compile(rb'"timestamp"\s*:\s*"([^"]{10,40})"')
CHUNK = 1024 * 1024
DEFAULT_LIMIT = 40 * 1024 * 1024  # bytes per second; the LaCie drops off USB when flooded
SECURITY = "/usr/bin/security"
DISKUTIL = "/usr/sbin/diskutil"
ATTACH_GRACE = 15  # seconds an attach command gets to return once the vault is visibly mounted
STRIP_NEWLINE = ("/usr/bin/tr", "-d", "\n")  # `security -w` ends the secret with a newline, which is not part of the passphrase


class VaultError(Exception):
    pass


def now():
    return datetime.now(timezone.utc).isoformat(timespec="seconds")


def is_skipped_name(name):
    return name.startswith("._") or name in (".DS_Store", MARKER, CATALOG, LOCK)


def safe_relative(name):
    pure = PurePosixPath(name[2:] if name.startswith("./") else name)
    if pure.is_absolute() or ".." in pure.parts or not pure.parts:
        raise VaultError(f"unsafe path in source: {name}")
    return pure


class Throttle:
    def __init__(self, limit):
        self.limit, self.start, self.done = limit, time.monotonic(), 0

    def wrote(self, count):
        self.done += count
        if self.limit:
            ahead = self.done / self.limit - (time.monotonic() - self.start)
            if ahead > 0:
                time.sleep(ahead)


def read_back(path, prefix_bytes=None):
    """Hash a file from disk, bypassing the page cache where the OS allows it."""
    full, prefix, seen = hashlib.sha256(), hashlib.sha256(), 0
    with open(path, "rb") as handle:
        if hasattr(fcntl, "F_NOCACHE"):
            fcntl.fcntl(handle.fileno(), fcntl.F_NOCACHE, 1)
        for chunk in iter(lambda: handle.read(CHUNK), b""):
            full.update(chunk)
            if prefix_bytes is not None and seen < prefix_bytes:
                prefix.update(chunk[: prefix_bytes - seen])
            seen += len(chunk)
    return full.hexdigest(), (prefix.hexdigest() if prefix_bytes is not None else None)


class Vault:
    def __init__(self, root, limit=DEFAULT_LIMIT):
        self.root = Path(root)
        if not (self.root / MARKER).is_file():
            raise VaultError(f"no vault at {self.root}: mount the vault volume first")
        self.throttle = Throttle(limit)
        path = self.root / CATALOG
        self.catalog = json.loads(path.read_text()) if path.exists() else {"version": 1, "files": {}}
        self.counts = {}

    @staticmethod
    def init(root):
        root = Path(root)
        root.mkdir(mode=0o700, parents=True, exist_ok=True)
        if any(entry.name not in (".DS_Store", ".fseventsd", ".Spotlight-V100", ".Trashes") for entry in root.iterdir()):
            raise VaultError(f"{root} is not empty; refusing to initialize")
        for relative in LAYOUT:
            (root / relative).mkdir(mode=0o700, parents=True, exist_ok=True)
        (root / MARKER).write_text(json.dumps({"created_at": now(), "layout": LAYOUT}) + "\n")
        os.chmod(root / MARKER, 0o600)
        vault = Vault(root)
        vault.save()
        return vault

    def count(self, key):
        self.counts[key] = self.counts.get(key, 0) + 1

    def save(self):
        self.catalog["updated_at"] = now()
        target = self.root / CATALOG
        temporary = target.with_name(f".{CATALOG}.tmp-{os.getpid()}")
        descriptor = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        with os.fdopen(descriptor, "w") as handle:
            json.dump(self.catalog, handle, indent=1, sort_keys=True)
            handle.write("\n")
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(temporary, target)

    def entry(self, relative):
        """Catalog entry for a vault path, hashing an uncatalogued file on demand."""
        files = self.catalog["files"]
        if relative not in files and (self.root / relative).is_file():
            path = self.root / relative
            files[relative] = {"size": path.stat().st_size, "sha256": read_back(path)[0], "sources": []}
        return files.get(relative)

    def place(self, relative, open_source, label, mtime=None, scan_timestamps=False):
        """Copy one source into vault path `relative`. Returns the outcome name."""
        relative = str(safe_relative(relative))
        digest, size = hashlib.sha256(), 0
        with open_source() as source:
            for chunk in iter(lambda: source.read(CHUNK), b""):
                digest.update(chunk)
                size += len(chunk)
        source_sha = digest.hexdigest()
        existing = self.entry(relative)
        if existing and existing["sha256"] == source_sha:
            existing["sources"] = sorted(set(existing.get("sources", [])) | {label})
            return "unchanged"
        if existing and existing["size"] > size:
            # An older copy of a transcript the vault already holds in longer form.
            if read_back(self.root / relative, size)[1] == source_sha:
                existing["sources"] = sorted(set(existing.get("sources", [])) | {label})
                return "contained"
        variant = self._variant_path(relative, source_sha)
        if variant in self.catalog["files"]:
            entry = self.catalog["files"][variant]
            entry["sources"] = sorted(set(entry.get("sources", [])) | {label})
            return "unchanged"

        target = self.root / relative
        target.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        temporary = target.with_name(f".{target.name}.tmp-{os.getpid()}")
        first = last = None
        copied, copy_digest = 0, hashlib.sha256()
        descriptor = os.open(temporary, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
        try:
            with open_source() as source, os.fdopen(descriptor, "wb") as sink:
                if scan_timestamps:
                    for line in source:
                        sink.write(line)
                        copy_digest.update(line)
                        copied += len(line)
                        self.throttle.wrote(len(line))
                        match = TIMESTAMP.search(line)
                        if match:
                            stamp = match.group(1).decode("ascii", "replace")
                            first = first or stamp
                            last = stamp
                else:
                    for chunk in iter(lambda: source.read(CHUNK), b""):
                        sink.write(chunk)
                        copy_digest.update(chunk)
                        copied += len(chunk)
                        self.throttle.wrote(len(chunk))
                sink.flush()
                os.fsync(sink.fileno())
            if copy_digest.hexdigest() != source_sha:
                raise VaultError(f"source changed while copying: {relative}")
            prefix_size = existing["size"] if existing else None
            disk_sha, prefix_sha = read_back(temporary, prefix_size)
            if disk_sha != source_sha:
                raise VaultError(f"read-back mismatch for {relative}")
            if mtime is not None:
                os.utime(temporary, (mtime, mtime))
            grown = existing is not None and copied > existing["size"] and prefix_sha == existing["sha256"]
            if existing is None or grown:
                os.replace(temporary, target)
                outcome, final = ("grown" if grown else "new"), relative
            else:
                os.replace(temporary, self.root / variant)
                outcome, final = "variant", variant
        except BaseException:
            temporary.unlink(missing_ok=True)
            raise
        previous = self.catalog["files"].get(final, {})
        self.catalog["files"][final] = {
            "size": copied,
            "sha256": source_sha,
            "sources": sorted(set(previous.get("sources", [])) | {label}),
            "first_event": first if scan_timestamps else None,
            "last_event": last if scan_timestamps else None,
            "ingested_at": now(),
        }
        return outcome

    @staticmethod
    def _variant_path(relative, sha):
        pure = PurePosixPath(relative)
        return str(pure.with_name(f"{pure.stem}.variant-{sha[:8]}{pure.suffix}"))

    def _record(self, outcome):
        self.count(outcome)
        if sum(self.counts.values()) % 200 == 0:
            self.save()

    def _items(self, source):
        """Yield (relative name, opener, mtime) for regular files in a directory or tar."""
        source = Path(source)
        if source.is_dir():
            for path in sorted(source.rglob("*")):
                if path.is_dir() and not path.is_symlink():
                    continue
                parts = path.relative_to(source).parts
                if path.is_symlink() or not path.is_file() or any(is_skipped_name(p) for p in parts):
                    self.count("skipped")
                    continue
                yield str(path.relative_to(source)), (lambda p=path: open(p, "rb")), path.stat().st_mtime
        elif tarfile.is_tarfile(source):
            with tarfile.open(source, "r:") as archive:
                for member in archive:
                    parts = PurePosixPath(member.name).parts
                    if not member.isfile() or any(is_skipped_name(p) for p in parts):
                        if member.issym() or member.islnk():
                            self.count("skipped")
                        continue
                    yield member.name, (lambda m=member: archive.extractfile(m)), member.mtime
        else:
            raise VaultError(f"source is neither a directory nor a tar: {source}")

    def ingest(self, kind, source, label):
        for name, opener, mtime in self._items(source):
            base = PurePosixPath(name).name
            if kind == "claude-code":
                relative = f"raw/claude-code/projects/{safe_relative(name)}"
            else:
                match = CODEX_ROLLOUT.match(base)
                if not match:
                    self.count("not_a_rollout")
                    continue
                relative = "raw/codex/sessions/{}/{}/{}/{}".format(*match.groups(), base)
            try:
                outcome = self.place(relative, opener, label, mtime, scan_timestamps=base.endswith(".jsonl"))
            except VaultError as error:
                if "source changed" not in str(error):
                    raise
                outcome = "changing_skipped"
            self._record(outcome)
        self.save()

    def add(self, source, destination, label):
        source = Path(source)
        if source.is_file() and not tarfile.is_tarfile(source):
            items = [(source.name, lambda: open(source, "rb"), source.stat().st_mtime)]
        else:
            items = self._items(source)
        for name, opener, mtime in items:
            relative = f"{safe_relative(destination)}/{safe_relative(name)}"
            self._record(self.place(relative, opener, label, mtime, scan_timestamps=name.endswith(".jsonl")))
        self.save()

    def adopt(self, relative, label):
        """Catalog files a trusted writer placed inside the vault, such as the corpus normalizer."""
        base = self.root / safe_relative(relative)
        paths = [base] if base.is_file() else sorted(p for p in base.rglob("*") if p.is_file() and not p.is_symlink())
        for path in paths:
            if path.name.startswith("."):
                continue
            first = last = None
            if path.suffix == ".jsonl":
                with open(path, "rb") as handle:
                    for line in handle:
                        match = TIMESTAMP.search(line)
                        if match:
                            stamp = match.group(1).decode("ascii", "replace")
                            first = first or stamp
                            last = stamp
            self.catalog["files"][str(path.relative_to(self.root))] = {
                "size": path.stat().st_size,
                "sha256": read_back(path)[0],
                "sources": [label],
                "first_event": first,
                "last_event": last,
                "ingested_at": now(),
            }
            self._record("adopted")
        self.save()

    def snapshot(self, database, label, only_if_changed=False):
        """Consistent SQLite copy into db-snapshots/<stem>/<UTC date>/<name>."""
        database = Path(database)
        stat = database.stat()
        source_stat = {"size": stat.st_size, "mtime_ns": stat.st_mtime_ns}
        prefix = f"db-snapshots/{database.stem}/"
        if only_if_changed and any(
            path.startswith(prefix) and entry.get("source_stat") == source_stat
            for path, entry in self.catalog["files"].items()
        ):
            self.count("snapshot_unchanged")
            return None
        day = datetime.now(timezone.utc).strftime("%Y-%m-%d")
        relative = f"{prefix}{day}/{database.name}"
        target = self.root / relative
        if target.exists():
            raise VaultError(f"snapshot already exists: {relative}")
        target.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        temporary = target.with_name(f".{target.name}.tmp-{os.getpid()}")
        source = sqlite3.connect(f"file:{quote(str(database))}?mode=ro", uri=True)
        copy = sqlite3.connect(str(temporary))
        page_size = source.execute("pragma page_size").fetchone()[0]

        def progress(status, remaining, total):
            self.throttle.wrote(2560 * page_size)

        try:
            source.backup(copy, pages=2560, progress=progress)
            copy.execute("pragma journal_mode=delete")
            copy.commit()
            copy.close()
            check = sqlite3.connect(f"file:{quote(str(temporary))}?mode=ro", uri=True)
            if check.execute("pragma quick_check").fetchone()[0] != "ok":
                raise VaultError(f"snapshot failed quick_check: {relative}")
            tables = [r[0] for r in source.execute("select name from sqlite_master where type='table'")]
            for table in tables:
                if check.execute(f'select count(*) from "{table}"').fetchone()[0] != source.execute(f'select count(*) from "{table}"').fetchone()[0]:
                    raise VaultError(f"snapshot row count differs in {table}")
            check.close()
            os.chmod(temporary, 0o600)
            os.replace(temporary, target)
        except BaseException:
            temporary.unlink(missing_ok=True)
            raise
        finally:
            source.close()
        self.catalog["files"][relative] = {
            "size": target.stat().st_size,
            "sha256": read_back(target)[0],
            "sources": [label],
            "source_stat": source_stat,
            "ingested_at": now(),
        }
        self.count("snapshot_new")
        self.save()
        return relative

    def verify(self):
        problems = {}
        for relative, entry in sorted(self.catalog["files"].items()):
            path = self.root / relative
            if not path.is_file():
                problems[relative] = "missing"
            elif read_back(path)[0] != entry["sha256"]:
                problems[relative] = "sha256 mismatch"
        return problems


def _mount_point(attach_output, fallback):
    """The mounted path from `hdiutil attach` output (tab-separated: device, type, mount point)."""
    mounted = None
    for line in attach_output.splitlines():
        last = line.split("\t")[-1].strip()
        if last.startswith("/"):
            mounted = last
    return mounted or str(fallback)


def detach_image(mounted, hdiutil="hdiutil", timeout=120):
    """(ok, message). Never forced: a detach that fails leaves the vault mounted, which loses nothing."""
    try:
        proc = subprocess.run([hdiutil, "detach", str(mounted)], stdin=subprocess.DEVNULL, capture_output=True,
                              text=True, timeout=timeout)
    except (OSError, subprocess.TimeoutExpired) as error:
        return False, str(error)
    return proc.returncode == 0, (proc.stderr or proc.stdout).strip()[-300:]


def stuck_attachment(image, hdiutil="hdiutil", timeout=30):
    """The whole-disk device of `image` when it is attached but none of its volumes is mounted, else None.
    That is how an image is left when its drive drops off and comes back: every later attach fails or
    hangs until it is detached. The question is advisory, so any failure to ask means None."""
    try:
        proc = subprocess.run([hdiutil, "info", "-plist"], stdin=subprocess.DEVNULL, capture_output=True, timeout=timeout)
        images = plistlib.loads(proc.stdout).get("images", []) if proc.returncode == 0 else []
    except (OSError, subprocess.TimeoutExpired, plistlib.InvalidFileException, ExpatError, ValueError, AttributeError):
        return None
    wanted = os.path.realpath(image)
    for entry in images:
        if os.path.realpath(str(entry.get("image-path", ""))) != wanted:
            continue
        entities = entry.get("system-entities", [])
        if any(entity.get("mount-point") for entity in entities):
            return None
        devices = [entity for entity in entities if entity.get("dev-entry")]
        whole = [entity for entity in devices if entity.get("content-hint") == "GUID_partition_scheme"] or devices
        return min((entity["dev-entry"] for entity in whole), key=lambda device: (len(device), device), default=None)
    return None


def keychain_setup(item):
    """The command the owner runs once, in a terminal, to store the passphrase. It prompts for it."""
    return f"security add-generic-password -U -s {item} -a ai-history-vault -T {SECURITY} -w"


def _await_attach(proc, vault_root, timeout):
    """Wait for an attach command: (returncode, stdout, stderr, ended). returncode is None when the timeout
    passed with no vault mounted. A command still running ATTACH_GRACE seconds after the vault is mounted is
    ended and counted as attached (ended=True): on a busy drive `diskutil image attach` mounted the vault and
    then had not returned 50 s later."""
    deadline = time.monotonic() + timeout
    mounted_at = None
    while True:
        try:
            out, err = proc.communicate(timeout=0.5)
            return proc.returncode, out, err, False
        except subprocess.TimeoutExpired:
            pass
        moment = time.monotonic()
        if mounted_at is None and (Path(vault_root) / MARKER).is_file():
            mounted_at = moment
        if moment > deadline or (mounted_at is not None and moment - mounted_at > ATTACH_GRACE):
            proc.kill()
            proc.communicate()
            return (None if mounted_at is None else 0), "", "", mounted_at is not None


def _run_attach(image, vault_root, hdiutil, timeout, passphrase_item, security, diskutil):
    """Attach the image: (returncode, stdout, stderr, ended) as _await_attach gives them. With a keychain entry,
    its secret flows `security` -> `tr` -> `diskutil image attach --stdinpass` through pipes this process never
    reads, so it reaches no argument, log, or memory of ours. `diskutil image attach` is used there because
    `hdiutil attach` first scans the whole image for free space in a helper process: minutes on a large image
    on a slow drive, and the helper outlives a timeout with the image locked."""
    piped = {"stdout": subprocess.PIPE, "stderr": subprocess.PIPE, "text": True}
    if not passphrase_item:
        proc = subprocess.Popen([hdiutil, "attach", "-nobrowse", str(image)], stdin=subprocess.DEVNULL, **piped)
        result = _await_attach(proc, vault_root, timeout)
        if result[0] is None:
            raise VaultError(f"attaching {image} timed out after {timeout}s waiting for a passphrase; store it as a "
                             "keychain entry and pass --passphrase-item (docs/company-os/AI_HISTORY_VAULT.md)")
        return result
    lookup = [security, "find-generic-password", "-s", passphrase_item]  # without -w this reads attributes only
    found = subprocess.run(lookup, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=30)
    if found.returncode:
        raise VaultError(f"no keychain entry named {passphrase_item}; create it once in a terminal with: "
                         f"{keychain_setup(passphrase_item)}")
    reader = subprocess.Popen([*lookup[:2], "-w", *lookup[2:]], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                              stderr=subprocess.DEVNULL)
    strip = subprocess.Popen(STRIP_NEWLINE, stdin=reader.stdout, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    reader.stdout.close()
    try:
        proc = subprocess.Popen([diskutil, "image", "attach", "--stdinpass", "--nobrowse", str(image)],
                                stdin=strip.stdout, **piped)
        result = _await_attach(proc, vault_root, timeout)
    finally:
        strip.stdout.close()
        read = reader.poll()  # None while `security` is still waiting, which only a keychain prompt explains
        for helper in (reader, strip):
            if helper.poll() is None:
                helper.kill()
            helper.wait()
    if result[0] is None and read is None:
        raise VaultError(f"attaching {image} timed out after {timeout}s reading keychain entry {passphrase_item}; "
                         f"a keychain prompt nobody answered means {SECURITY} is not allowed to read it. "
                         f"Store it again with: {keychain_setup(passphrase_item)}")
    if result[0] is None:
        raise VaultError(f"attaching {image} did not mount the vault within {timeout}s after the passphrase was "
                         "handed over; is its drive busy? Raise --mount-timeout if it is only slow")
    if result[0] and read:
        raise VaultError(f"could not read keychain entry {passphrase_item} (security exited {read}); "
                         f"store it again with: {keychain_setup(passphrase_item)}")
    return result


def attach_image(image, vault_root, hdiutil="hdiutil", timeout=300, passphrase_item=None, security=SECURITY,
                 diskutil=DISKUTIL):
    """Attach the vault's disk image when the vault is not mounted. Returns the mount point attached, or
    None when the vault was already mounted. The passphrase must come from the keychain: stdin is closed,
    and a prompt nobody answers ends at the timeout. `passphrase_item` names the keychain entry to pipe
    into `diskutil image attach`; without it hdiutil has to find the passphrase by itself."""
    if (Path(vault_root) / MARKER).is_file():
        return None
    image = Path(image)
    if not image.exists():
        raise VaultError(f"vault image {image} not found; is its drive connected?")
    for _ in range(4):  # the same image can be left attached more than once
        stuck = stuck_attachment(image, hdiutil)
        if not stuck:
            break
        ok, message = detach_image(stuck, hdiutil)
        if not ok:
            raise VaultError(f"{image} is attached as {stuck} with no volume mounted, and detaching it failed: {message}")
        print(json.dumps({"ok": True, "at": now(), "note": f"{image} was attached as {stuck} with no volume mounted; detached it to attach again"}),
              file=sys.stderr)
    try:
        code, out, err, ended = _run_attach(image, vault_root, hdiutil, timeout, passphrase_item, security, diskutil)
    except OSError as error:
        raise VaultError(f"could not run {hdiutil}, {diskutil} or {security}: {error}") from None
    if code:
        raise VaultError(f"could not attach {image}: {(err or out).strip()[-300:]}")
    if ended:
        print(json.dumps({"ok": True, "at": now(), "note": f"the attach command had not returned {ATTACH_GRACE}s after "
                          f"the vault mounted at {vault_root}; it was ended and the run goes on"}), file=sys.stderr)
    mounted = _mount_point(out, vault_root)
    deadline = time.monotonic() + timeout
    while not (Path(vault_root) / MARKER).is_file():
        if time.monotonic() > deadline:
            detach_image(mounted, hdiutil)  # the image held no vault at that path: leave nothing attached
            raise VaultError(f"attached {image} at {mounted}, but no vault appeared at {vault_root}")
        time.sleep(0.5)
    return mounted


def lock_holder(lock):
    """Who may still be running the capture that wrote `lock`, or None when nothing can be: the lock is
    gone, older than LOCK_MAX_AGE, or names a process on this machine that no longer exists. A crash, a
    kill, or the vault's drive dropping off mid-capture all leave the lock behind."""
    try:
        age = time.time() - lock.stat().st_mtime
        text = lock.read_text(encoding="utf-8")
    except FileNotFoundError:
        return None
    except OSError:
        return "an unreadable lock"
    if age > LOCK_MAX_AGE:
        return None
    try:
        owner = json.loads(text) if text.strip() else {}
    except ValueError:
        owner = {}
    pid, host = owner.get("pid") if isinstance(owner, dict) else None, owner.get("host") if isinstance(owner, dict) else None
    if not isinstance(pid, int) or isinstance(pid, bool) or pid <= 0:
        return f"an unnamed process, lock written {int(age // 60)} min ago"
    if host == socket.gethostname():
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return None
        except PermissionError:
            pass
    return f"pid {pid} on {host}, started {owner.get('started')}"


def capture(vault, claude_projects, codex_home):
    lock = vault.root / LOCK
    for attempt in (1, 2):
        try:
            descriptor = os.open(lock, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
            break
        except FileExistsError as error:
            holder = lock_holder(lock)
            if holder or attempt == 2:
                raise VaultError(f"another capture ({holder or 'just started'}) holds {lock}; it is cleared by the next "
                                 f"capture once that process is gone, or after {LOCK_MAX_AGE // 3600} hours") from error
            lock.unlink(missing_ok=True)
            vault.counts["stale_lock_cleared"] = vault.counts.get("stale_lock_cleared", 0) + 1
    with os.fdopen(descriptor, "w", encoding="utf-8") as handle:
        json.dump({"pid": os.getpid(), "host": socket.gethostname(), "started": now()}, handle)
    try:
        if Path(claude_projects).is_dir():
            vault.ingest("claude-code", claude_projects, "live:claude-code")
        for folder in ("sessions", "archived_sessions"):
            if (Path(codex_home) / folder).is_dir():
                vault.ingest("codex", Path(codex_home) / folder, f"live:codex-{folder}")
        for database in sorted(Path(codex_home).glob("thread_history_*.sqlite")):
            vault.snapshot(database, "live:codex-thread-history", only_if_changed=True)
    finally:
        lock.unlink(missing_ok=True)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--vault", required=True, help="vault root on the mounted volume")
    parser.add_argument("--limit-mbps", type=float, default=DEFAULT_LIMIT / 1024 / 1024, help="write throttle; 0 disables")
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("init")
    ingest = commands.add_parser("ingest")
    ingest.add_argument("--kind", choices=("claude-code", "codex"), required=True)
    ingest.add_argument("--source", required=True)
    ingest.add_argument("--label", required=True)
    add = commands.add_parser("add")
    add.add_argument("--source", required=True)
    add.add_argument("--dest", required=True, help="vault-relative directory")
    add.add_argument("--label", required=True)
    adopt = commands.add_parser("adopt")
    adopt.add_argument("--path", required=True, help="vault-relative file or directory already written in place")
    adopt.add_argument("--label", required=True)
    snapshot = commands.add_parser("snapshot")
    snapshot.add_argument("--database", required=True)
    snapshot.add_argument("--label", required=True)
    snapshot.add_argument("--only-if-changed", action="store_true")
    capture_command = commands.add_parser("capture")
    capture_command.add_argument("--claude-projects", default=str(Path.home() / ".claude/projects"))
    capture_command.add_argument("--codex-home", default=str(Path.home() / ".codex"))
    capture_command.add_argument("--image", help="the vault's disk image, attached first when the vault is not mounted")
    commands.add_parser("verify")
    with_command = commands.add_parser("with", help="run a command with the vault mounted: with --image IMAGE -- CMD ...")
    with_command.add_argument("--image", required=True, help="the vault's disk image, attached when the vault is not mounted")
    for attaching in (capture_command, with_command):
        attaching.add_argument("--passphrase-item", help="keychain entry (service name) whose secret unlocks the image")
        attaching.add_argument("--hdiutil", default="hdiutil", help=argparse.SUPPRESS)
        attaching.add_argument("--security", default=SECURITY, help=argparse.SUPPRESS)
        attaching.add_argument("--diskutil", default=DISKUTIL, help=argparse.SUPPRESS)
        attaching.add_argument("--mount-timeout", type=float, default=300, help="seconds to wait for the attach")
    with_command.add_argument("cmd", nargs=argparse.REMAINDER, help="the command, after --")
    args = parser.parse_args(argv)

    try:
        if args.command == "init":
            Vault.init(args.vault)
            print(json.dumps({"ok": True, "vault": args.vault, "initialized": True}))
            return 0
        command = args.cmd[1:] if getattr(args, "cmd", [])[:1] == ["--"] else getattr(args, "cmd", [])
        if args.command == "with" and not command:
            raise VaultError("give the command to run after --")
        attached = None
        if args.command in ("capture", "with") and args.image:
            attached = attach_image(args.image, args.vault, args.hdiutil, args.mount_timeout, args.passphrase_item,
                                    args.security, args.diskutil)
        try:
            if args.command == "with":
                return subprocess.run(command, stdin=subprocess.DEVNULL).returncode
            return _run(args, attached)
        finally:
            if attached:
                ok, message = detach_image(attached, args.hdiutil)
                if not ok:
                    print(json.dumps({"ok": True, "at": now(), "warning": f"{args.command} finished, but could not detach {attached}: {message}"}),
                          file=sys.stderr)
    except VaultError as error:
        print(json.dumps({"ok": False, "at": now(), "error": str(error)}), file=sys.stderr)
        return 2


def _run(args, attached):
    try:
        vault = Vault(args.vault, limit=args.limit_mbps * 1024 * 1024)
        if args.command == "ingest":
            vault.ingest(args.kind, args.source, args.label)
        elif args.command == "add":
            vault.add(args.source, args.dest, args.label)
        elif args.command == "adopt":
            vault.adopt(args.path, args.label)
        elif args.command == "snapshot":
            vault.snapshot(args.database, args.label, args.only_if_changed)
        elif args.command == "capture":
            capture(vault, args.claude_projects, args.codex_home)
        elif args.command == "verify":
            problems = vault.verify()
            print(json.dumps({"ok": not problems, "files": len(vault.catalog["files"]), "problems": problems}, sort_keys=True))
            return 0 if not problems else 1
        result = {"ok": True, "at": now(), "command": args.command, "counts": vault.counts, "files": len(vault.catalog["files"])}
        if args.command == "capture":
            result["attached"] = bool(attached)
        print(json.dumps(result, sort_keys=True))
        return 0
    except VaultError as error:
        print(json.dumps({"ok": False, "at": now(), "error": str(error)}), file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
