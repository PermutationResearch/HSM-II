"""Private, temporary processing copies of read-only SQLite history sources.

The logical backup includes committed WAL data and never changes the source.
An explicitly supplied keep_path belongs on the owner's encrypted archive; its
verified receipt fixes the capture cutoff across resumed processing. Receipts
describe the logical snapshot, not a physical digest of a changing source file.
"""

import hashlib
import json
import os
import shutil
import sqlite3
import stat
import tempfile
from contextlib import contextmanager
from pathlib import Path

SCHEMA = "hsm.sqlite_processing_snapshot.v1"


def _sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for block in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def _receipt_path(path):
    return Path(str(path) + ".receipt.json")


def _verified_keeper(path, source):
    receipt = _receipt_path(path)
    if not path.exists() and not receipt.exists():
        return None
    if path.is_symlink() or receipt.is_symlink() or not path.is_file() or not receipt.is_file():
        raise FileExistsError("Kept snapshot requires an existing complete, regular receipt pair")
    if any(stat.S_IMODE(p.stat().st_mode) != 0o600 for p in (path, receipt)):
        raise ValueError("Kept snapshot and receipt must have mode 0600")
    info = json.loads(receipt.read_text(encoding="utf-8"))
    if info.get("schema") != SCHEMA or info.get("original_path") != str(source):
        raise ValueError("Kept snapshot receipt belongs to a different source or schema")
    if path.stat().st_size != info.get("snapshot_bytes") or _sha256(path) != info.get("snapshot_sha256"):
        raise ValueError("Kept snapshot failed receipt checksum verification")
    return {key: info[key] for key in ("snapshot_sha256", "snapshot_bytes", "snapshot_consistency")}


def _backup(source, destination):
    descriptor = os.open(destination, os.O_CREAT | os.O_EXCL | os.O_RDWR, 0o600)
    os.close(descriptor)
    reader = sqlite3.connect(source.as_uri() + "?mode=ro", uri=True)
    target = sqlite3.connect(destination)
    try:
        reader.execute("PRAGMA query_only=ON")
        reader.execute("BEGIN")
        reader.execute("SELECT name FROM sqlite_master LIMIT 1").fetchone()
        reader.backup(target, pages=8192, sleep=0.05)
        target.commit()
        if target.execute("PRAGMA journal_mode=DELETE").fetchone()[0] != "delete":
            raise RuntimeError("Processing snapshot did not finalize in DELETE journal mode")
    finally:
        target.close()
        reader.close()
    with destination.open("rb") as handle:
        os.fsync(handle.fileno())


def _persist(snapshot, kept, info):
    kept.parent.mkdir(parents=True, mode=0o700, exist_ok=True)
    descriptor, name = tempfile.mkstemp(prefix=".sqlite-snapshot-", dir=kept.parent)
    temporary = Path(name)
    try:
        with os.fdopen(descriptor, "wb") as output, snapshot.open("rb") as source:
            shutil.copyfileobj(source, output, length=1024 * 1024)
            output.flush()
            os.fsync(output.fileno())
        if _sha256(temporary) != info["snapshot_sha256"]:
            raise RuntimeError("Kept snapshot read-back checksum did not match")
        # Linking a completed same-volume temporary file cannot replace an
        # existing kept file. An interrupted receipt write stays visibly invalid.
        os.link(temporary, kept)
        receipt = {
            "schema": SCHEMA, "kept_path": str(kept),
            **{key: info[key] for key in (
                "original_path", "snapshot_sha256", "snapshot_bytes", "snapshot_consistency",
            )},
        }
        descriptor = os.open(_receipt_path(kept), os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
        with os.fdopen(descriptor, "w", encoding="utf-8") as output:
            json.dump(receipt, output, sort_keys=True, indent=2)
            output.write("\n")
            output.flush()
            os.fsync(output.fileno())
    finally:
        temporary.unlink(missing_ok=True)


@contextmanager
def processing_snapshot(source, *, keep_path=None, reserve_bytes=2 * 1024**3):
    """Yield ``(processing_path, info)`` and remove the local copy on exit.

    Stage one WAL-aware logical backup when local space allows main+WAL+reserve.
    A verified retained snapshot is reused even when the live source grows. On
    insufficient space, use that retained snapshot directly, or the original
    source when no capture exists (the caller must read that source WAL-aware).
    Raw source files, existing unverified keepers and unrelated files are never
    modified or removed. The caller alone decides which live source to retain.
    """
    source = Path(source).expanduser().absolute()
    if not source.is_file():
        raise FileNotFoundError(source)
    if reserve_bytes < 0:
        raise ValueError("reserve_bytes must be nonnegative")
    kept = Path(keep_path).expanduser().absolute() if keep_path is not None else None
    verified = _verified_keeper(kept, source) if kept is not None else None
    info = {
        "original_path": str(source), "staged": False,
        "snapshot_sha256": None, "snapshot_bytes": None,
        "kept_path": str(kept) if verified else None,
        "reused_kept_snapshot": bool(verified),
        "snapshot_consistency": "source_database_not_snapshotted",
        **(verified or {}),
    }
    processing_source = kept if verified else source
    wal = Path(str(processing_source) + "-wal")
    estimate = processing_source.stat().st_size + (wal.stat().st_size if wal.is_file() else 0)
    local_root = Path(tempfile.gettempdir())
    if shutil.disk_usage(local_root).free < estimate + reserve_bytes:
        info["fallback_reason"] = "insufficient_local_space"
        yield processing_source, info
        return
    with tempfile.TemporaryDirectory(prefix="agent-me-sqlite-", dir=local_root) as directory:
        processing = Path(directory) / "processing.sqlite3"
        if verified:
            descriptor = os.open(processing, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
            with os.fdopen(descriptor, "wb") as output, kept.open("rb") as source_handle:
                shutil.copyfileobj(source_handle, output, length=1024 * 1024)
            if _sha256(processing) != info["snapshot_sha256"]:
                raise RuntimeError("Staged retained snapshot checksum did not match")
        else:
            _backup(source, processing)
            info.update({
                "snapshot_sha256": _sha256(processing), "snapshot_bytes": processing.stat().st_size,
                "snapshot_consistency": "sqlite_read_transaction_backup",
            })
            if kept is not None:
                _persist(processing, kept, info)
                info["kept_path"] = str(kept)
        info["staged"] = True
        yield processing, info
