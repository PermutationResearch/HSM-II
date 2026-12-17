#!/usr/bin/env python3
"""Build an additive, local Agent-Me work index from native and archived AI history.

Raw sources are never modified. Archive members are read one at a time, not
extracted wholesale. This is work evidence, not automatic personal memory.
Requires the owner's local ai-history-kit for Claude/Codex role attribution.
"""

from __future__ import annotations

import argparse
import hashlib
import importlib
import json
import os
import shutil
import sqlite3
import sys
import tarfile
import tempfile
import time
from collections import Counter
from pathlib import Path

import ai_conversation_corpus as corpus
import ai_corpus_semantic_index as index


def digest(text):
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


class WorkArchive:
    def __init__(self, path, *, resume=False, redactor=None, catalogue=None):
        self.path = index._outside_repository(path)
        existing = self.path.exists()
        if existing and not resume:
            raise FileExistsError(self.path)
        self.path.parent.mkdir(parents=True, mode=0o700, exist_ok=True)
        if not existing:
            descriptor = os.open(self.path, os.O_CREAT | os.O_EXCL | os.O_RDWR, 0o600)
            os.close(descriptor)
        self.db = sqlite3.connect(self.path)
        if not existing:
            index._database_schema(self.db)
        # This is a rebuildable candidate, never the attached immutable index.
        # Append ingestion writes to a bounded WAL; finalization returns to a
        # standalone file before immutable readers receive it.
        self.db.execute("PRAGMA journal_mode=WAL")
        self.db.execute("PRAGMA synchronous=NORMAL")
        self.db.execute("PRAGMA cache_size=-524288")
        self.db.execute("PRAGMA wal_autocheckpoint=131072")
        self.db.execute(
            "CREATE TABLE IF NOT EXISTS event_identity(digest TEXT PRIMARY KEY) WITHOUT ROWID"
        )
        self.db.execute(
            "CREATE TABLE IF NOT EXISTS record_origins(conversation_id TEXT, origin TEXT, PRIMARY KEY(conversation_id, origin)) WITHOUT ROWID"
        )
        self.db.execute(
            "CREATE TABLE IF NOT EXISTS source_files(origin TEXT PRIMARY KEY, records INTEGER, events INTEGER)"
        )
        self.db.execute(
            "CREATE TABLE IF NOT EXISTS file_inputs(digest TEXT PRIMARY KEY, conversation_id TEXT) WITHOUT ROWID"
        )
        self.counts = Counter()
        self.sources = Counter()
        self.roles = Counter()
        self.redactor = redactor
        self.redactions = corpus.RedactionReport()
        if existing:
            metadata_counts = self.db.execute(
                "SELECT value FROM metadata WHERE key='counts'"
            ).fetchone()
            has_progress = self.db.execute(
                "SELECT 1 FROM sqlite_master WHERE name='build_progress'"
            ).fetchone()
            if metadata_counts:
                self.counts = Counter(json.loads(metadata_counts[0]))
            elif has_progress:
                self.counts = Counter(
                    dict(self.db.execute("SELECT key,value FROM build_progress"))
                )
            else:
                docs, chars = self.db.execute(
                    "SELECT count(*),COALESCE(sum(char_count),0) FROM documents"
                ).fetchone()
                self.counts.update(
                    {
                        "documents": docs,
                        "indexed_chars": chars,
                        "events": self.db.execute(
                            "SELECT COALESCE(sum(event_count),0) FROM conversations"
                        ).fetchone()[0],
                        "records_read": self.db.execute(
                            "SELECT COALESCE(sum(records),0) FROM source_files"
                        ).fetchone()[0],
                    }
                )
            self.sources.update(
                dict(
                    self.db.execute(
                        "SELECT source,sum(event_count) FROM conversations GROUP BY source"
                    )
                )
            )
            self.db.execute("DELETE FROM metadata")
        self.db.execute(
            "CREATE TABLE IF NOT EXISTS build_progress(key TEXT PRIMARY KEY,value INTEGER) WITHOUT ROWID"
        )

        self.known_origins = {
            row[0] for row in self.db.execute("SELECT origin FROM source_files")
        }
        self.known_fingerprints = dict(
            self.db.execute("SELECT digest,conversation_id FROM file_inputs")
        )
        self.db.execute(
            "CREATE TABLE IF NOT EXISTS build_state(key TEXT PRIMARY KEY,value TEXT) WITHOUT ROWID"
        )
        started = self.db.execute(
            "SELECT value FROM build_state WHERE key='started_at'"
        ).fetchone()
        parent_stat = self.path.parent.stat()
        inferred_start = (
            getattr(parent_stat, "st_birthtime", parent_stat.st_ctime)
            if existing
            else time.time()
        )
        self.started_at = float(started[0]) if started else inferred_start
        self.db.execute(
            "INSERT OR IGNORE INTO build_state VALUES('started_at',?)",
            (str(self.started_at),),
        )
        self.catalogue = {}
        self.catalogue_root = None
        self.catalogue_at = 0
        if catalogue and Path(catalogue).is_file():
            catalogue = Path(catalogue)
            self.catalogue = json.loads(catalogue.read_text()).get("files", {})
            self.catalogue_root = catalogue.parent
            self.catalogue_at = catalogue.stat().st_mtime

    def seen_file(self, source, path, origin):
        stat = path.stat()
        if origin in self.known_origins and stat.st_mtime <= self.started_at:
            self.counts["unchanged_inputs_reused"] += 1
            return None, True
        declared = None
        if self.catalogue_root:
            try:
                entry = self.catalogue.get(
                    path.relative_to(self.catalogue_root).as_posix()
                )
            except ValueError:
                entry = None
            if (
                entry
                and stat.st_size == entry.get("size")
                and stat.st_mtime <= self.catalogue_at
            ):
                declared = entry.get("sha256")
        proposed = digest(source + ":" + declared) if declared else None
        if proposed in self.known_fingerprints:
            fingerprint = proposed
        else:
            declared = None
            fingerprint = digest(source + ":" + corpus.file_sha256(path))
        conversation_id = self.known_fingerprints.get(fingerprint)
        if conversation_id:
            self.db.execute(
                "INSERT OR IGNORE INTO record_origins VALUES(?,?)",
                (conversation_id, origin),
            )
            self.db.execute(
                "INSERT OR IGNORE INTO source_files VALUES(?,1,0)", (origin,)
            )
            self.counts[
                "catalogue_declared_mirrors_reused"
                if declared
                else "duplicate_files_skipped"
            ] += 1
        return fingerprint, bool(conversation_id)

    def remember_file(self, fingerprint, record):
        self.known_fingerprints[fingerprint] = record["conversation_id"]
        self.db.execute(
            "INSERT OR IGNORE INTO file_inputs VALUES(?,?)",
            (fingerprint, record["conversation_id"]),
        )

    def add(self, record, origin):
        source = record["source"]
        conversation_id = record["conversation_id"]
        self.db.execute(
            "INSERT OR IGNORE INTO conversations VALUES(?,?,?,?,?,?,?)",
            (
                conversation_id,
                source,
                record.get("title"),
                record.get("created_at"),
                record.get("updated_at"),
                0,
                json.dumps(
                    {
                        **(record.get("provenance") or {}),
                        "trust": corpus.UNTRUSTED,
                        "instruction_authority": "none",
                    }
                ),
            ),
        )
        self.db.execute(
            "INSERT OR IGNORE INTO record_origins VALUES(?,?)",
            (conversation_id, origin),
        )
        ordinal = self.db.execute(
            "SELECT event_count FROM conversations WHERE conversation_id=?",
            (conversation_id,),
        ).fetchone()[0]
        inserted = 0
        for event in record.get("events", []):
            text = event.get("content", event.get("text", ""))
            if not isinstance(text, str):
                text = json.dumps(text, ensure_ascii=False)
            if self.redactor:
                text = self.redactor.text(text)
            text = corpus.redact_text(text, self.redactions, home_path=str(Path.home()))
            if corpus.scan_text(text):
                raise ValueError(f"Residual credential pattern in {source}")
            if not text.strip():
                continue
            kind, role = event.get("kind", "message"), event.get("role", "unknown")
            stamp = event.get("timestamp")
            event_identity = [source, conversation_id, kind, role, stamp, text]
            tool_name = event.get("tool") or (event.get("metadata") or {}).get(
                "tool_name"
            )
            if tool_name:
                event_identity.append({"tool_name": tool_name})
            event_digest = digest(
                json.dumps(
                    event_identity,
                    ensure_ascii=False,
                )
            )
            if not self.db.execute(
                "INSERT OR IGNORE INTO event_identity VALUES(?)", (event_digest,)
            ).rowcount:
                self.counts["duplicate_events_skipped"] += 1
                continue
            for chunk_index, start in enumerate(range(0, len(text), 2000)):
                chunk = text[start : start + 2000]
                cursor = self.db.execute(
                    "INSERT INTO documents(conversation_id,ordinal,chunk_index,kind,role,timestamp,tool_name,content_sha256,char_count,excerpt) VALUES(?,?,?,?,?,?,?,?,?,?)",
                    (
                        conversation_id,
                        ordinal,
                        chunk_index,
                        kind,
                        role,
                        stamp,
                        event.get("tool")
                        or (event.get("metadata") or {}).get("tool_name"),
                        digest(chunk),
                        len(chunk),
                        chunk,
                    ),
                )
                self.db.execute(
                    "INSERT INTO document_fts(rowid,text) VALUES(?,?)",
                    (cursor.lastrowid, chunk),
                )
                self.counts["documents"] += 1
                self.counts["indexed_chars"] += len(chunk)
            ordinal += 1
            inserted += 1
            self.roles[role] += 1
        self.db.execute(
            "UPDATE conversations SET event_count=?,updated_at=MAX(COALESCE(updated_at,''),COALESCE(?,'')) WHERE conversation_id=?",
            (ordinal, record.get("updated_at"), conversation_id),
        )
        self.db.execute(
            "INSERT INTO source_files VALUES(?,?,?) ON CONFLICT(origin) DO UPDATE SET records=records+1,events=events+excluded.events",
            (origin, 1, inserted),
        )
        self.counts["records_read"] += 1
        self.counts["events"] += inserted
        self.sources[source] += inserted
        self.db.executemany(
            "INSERT OR REPLACE INTO build_progress VALUES(?,?)", self.counts.items()
        )
        self.db.commit()
        if self.counts["records_read"] % 20 == 0:
            print(json.dumps({"progress": dict(self.counts)}), flush=True)
        if shutil.disk_usage(self.path.parent).free < 2 * 1024**3:
            raise RuntimeError(
                "Less than 2 GiB free; index remains incomplete and must not be attached"
            )

    def finish(self):
        self.counts["records"] = self.db.execute(
            "SELECT count(*) FROM conversations"
        ).fetchone()[0]
        self.roles = Counter(
            dict(self.db.execute("SELECT role,count(*) FROM documents GROUP BY role"))
        )
        metadata = {
            "schema": index.INDEX_SCHEMA,
            "trust": corpus.UNTRUSTED,
            "read_only_intent": True,
            "promotion_side_effects": False,
            "document_scope": "all_events",
            "embedding_backend": "none_lexical_only",
            "counts": dict(self.counts),
            "roles": dict(self.roles),
            "sources": [{"source": s, "events": n} for s, n in self.sources.items()],
            "excerpt_chars": 2000,
            "fts_chunk_chars": 2000,
        }
        self.db.executemany(
            "INSERT INTO metadata VALUES(?,?)",
            [(k, json.dumps(v)) for k, v in metadata.items()],
        )
        self.db.commit()
        checkpoint = self.db.execute("PRAGMA wal_checkpoint(TRUNCATE)").fetchone()
        if checkpoint[0] != 0:
            raise RuntimeError(
                "Final archive checkpoint is busy; do not attach sidecar-dependent index"
            )
        if self.db.execute("PRAGMA journal_mode=DELETE").fetchone()[0] != "delete":
            raise RuntimeError("Archive did not return to standalone journal mode")
        check = self.db.execute("PRAGMA quick_check").fetchone()[0]
        if check != "ok":
            raise RuntimeError(check)
        self.db.close()
        with self.path.open("rb") as handle:
            os.fsync(handle.fileno())
        return {
            **metadata,
            "index": str(self.path),
            "sha256": corpus.file_sha256(self.path),
            "bytes": self.path.stat().st_size,
            "quick_check": check,
        }


def kit_record(raw, redactor):
    source = raw["source"]
    events = []
    for event in raw["events"]:
        event = dict(event)
        event["content"] = redactor.text(event.pop("text", ""))
        event["trust"] = corpus.UNTRUSTED
        events.append(event)
    return {
        "source": source,
        "conversation_id": raw.get("conversation_id")
        or "conv_" + digest(f"{source}:{raw['identity']}")[:20],
        "title": redactor.text(raw.get("title") or ""),
        "created_at": raw.get("created_at"),
        "updated_at": raw.get("updated_at"),
        "events": events,
    }


def native_files(home, lacie, vault=None):
    archive = lacie / "AI-Agent-Data-Archive-2026-09-11"
    roots = [
        ("claude-code", home / ".claude/projects", "*.jsonl"),
        ("codex", home / ".codex/sessions", "rollout-*.jsonl*"),
        ("codex", home / ".codex/archived_sessions", "rollout-*.jsonl*"),
        ("claude-code", archive / "Claude/projects", "*.jsonl"),
        ("claude-code", archive / "Claude/sessions", "*.jsonl"),
        ("codex", archive / "Codex/sessions", "rollout-*.jsonl*"),
        ("codex", archive / "Codex/archived_sessions", "rollout-*.jsonl*"),
    ]
    if vault and vault.is_dir():
        roots += [
            ("claude-code", vault / "raw/claude-code", "*.jsonl"),
            ("codex", vault / "raw/codex", "rollout-*.jsonl*"),
            ("claude-code", vault / "raw/archive-2026-09-11/Claude", "*.jsonl"),
            ("codex", vault / "raw/archive-2026-09-11/Codex", "rollout-*.jsonl*"),
        ]
    for source, root, pattern in roots:
        if root.is_dir():
            for path in sorted(root.rglob(pattern)):
                if (
                    path.is_file()
                    and not path.is_symlink()
                    and not path.name.startswith("._")
                ):
                    yield source, root, path


def archive_files(lacie):
    root = lacie / "Mac Storage Archive"
    if root.is_dir():
        for folder in sorted(root.iterdir()):
            if folder.is_dir() and folder.name[:4].isdigit():
                for path in sorted(folder.iterdir()):
                    if (
                        path.is_file()
                        and path.suffix == ".tar"
                        and not path.name.startswith("._")
                    ):
                        if "claude" in path.name and "transcript" in path.name:
                            yield "claude-code", path
                        elif "codex" in path.name and "session" in path.name:
                            yield "codex", path


def run(args):
    sys.path.insert(0, str(args.history_kit))
    claude = importlib.import_module("aihistory.adapters.claude_code")
    codex = importlib.import_module("aihistory.adapters.codex")
    redactor = importlib.import_module("aihistory.redact").Redactor(args.home)
    # The kit clips tool payloads for its compact corpus. This archive retains full work.
    claude.clip = codex.clip = lambda value, *a, **kw: value
    readers = {"claude-code": claude.read_session, "codex": codex.read_rollout}
    target = WorkArchive(
        args.output / "work-index.sqlite3",
        resume=args.resume,
        redactor=redactor,
        catalogue=args.vault / "CATALOG.json",
    )
    report = {"completed": False, "inputs": [], "excluded": []}
    report_path = args.output / "IMPORT.json"
    try:
        previous_root = None
        for source, root, path in native_files(args.home, args.lacie, args.vault):
            if root != previous_root:
                print(
                    json.dumps(
                        {
                            "reading_source": source,
                            "root": str(root),
                            "counts": dict(target.counts),
                        }
                    ),
                    flush=True,
                )
                previous_root = root
            fingerprint, seen = target.seen_file(source, path, str(path))
            if seen:
                continue
            raw = readers[source](path, root)
            if raw:
                record = kit_record(raw, redactor)
                target.add(record, str(path))
                target.remember_file(fingerprint, record)
        print(json.dumps({"phase": "native_files", **target.counts}), flush=True)
        with tempfile.TemporaryDirectory(prefix="agent-me-member-") as directory:
            scratch = Path(directory)
            for source, path in archive_files(args.lacie):
                member_count = 0
                with tarfile.open(path, "r|") as archive:
                    for member in archive:
                        if not member.isfile() or not member.name.endswith(
                            (".jsonl", ".jsonl.zst")
                        ):
                            continue
                        parts = Path(member.name).parts
                        if (
                            member.name.startswith("/")
                            or ".." in parts
                            or Path(member.name).name.startswith("._")
                        ):
                            continue
                        local = scratch.joinpath(*parts)
                        local.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
                        handle = archive.extractfile(member)
                        with local.open("wb") as output:
                            os.chmod(local, 0o600)
                            shutil.copyfileobj(handle, output)
                        try:
                            origin = f"{path}::{member.name}"
                            fingerprint, seen = target.seen_file(source, local, origin)
                            if not seen:
                                raw = readers[source](local, scratch)
                                if raw:
                                    record = kit_record(raw, redactor)
                                    target.add(record, origin)
                                    target.remember_file(fingerprint, record)
                        finally:
                            local.unlink()
                        member_count += 1
                report["inputs"].append({"archive": str(path), "members": member_count})
                print(json.dumps({"phase": path.name, **target.counts}), flush=True)
        for source, path in [
            ("omp", args.home / ".omp/agent/sessions"),
            ("omp", args.home / ".pi/agent/sessions"),
        ]:
            if path.is_dir():
                for record in corpus.normalize_source(source, path, target.redactions):
                    target.add(record, str(path))
        print(json.dumps({"phase": "omp", **target.counts}), flush=True)
        from codex_thread_history_source import normalize_thread_history

        databases = [args.home / ".codex/thread_history_1.sqlite"]
        rescued = args.lacie / "Mac Storage Archive"
        if rescued.is_dir():
            databases += sorted(rescued.glob("*/codex-thread_history*.sqlite"))
        archive_db = args.lacie / "AI-Agent-Data-Archive-2026-09-11/Codex/databases"
        if archive_db.is_dir():
            databases += sorted(archive_db.glob("*thread_history*.sqlite*"))
        if args.vault.is_dir():
            databases += sorted(
                (args.vault / "db-snapshots").rglob("*thread_history*.sqlite")
            )
        from agent_me_sqlite_staging import processing_snapshot

        target.db.execute(
            "CREATE TABLE IF NOT EXISTS completed_databases(digest TEXT PRIMARY KEY,origin TEXT) WITHOUT ROWID"
        )
        for path in databases:
            if not path.is_file() or path.name.endswith(("-wal", "-shm")):
                continue
            keep = (
                args.output / "raw-snapshots/live-codex-thread-history.sqlite3"
                if path == databases[0]
                else None
            )
            print(json.dumps({"staging_database": str(path)}), flush=True)
            with processing_snapshot(path, keep_path=keep) as (processing, snapshot):
                digest_value = snapshot.get("snapshot_sha256")
                previous = (
                    target.db.execute(
                        "SELECT origin FROM completed_databases WHERE digest=?",
                        (digest_value,),
                    ).fetchone()
                    if digest_value
                    else None
                )
                if previous:
                    target.db.execute(
                        "INSERT OR IGNORE INTO record_origins SELECT conversation_id,? FROM record_origins WHERE origin=?",
                        (str(path), previous[0]),
                    )
                    target.db.execute(
                        "INSERT OR IGNORE INTO source_files VALUES(?,0,0)", (str(path),)
                    )
                    target.counts["duplicate_database_snapshots_skipped"] += 1
                    target.db.commit()
                    report["inputs"].append(
                        {
                            "database": str(path),
                            **snapshot,
                            "duplicate_snapshot_of": previous[0],
                        }
                    )
                    continue
                for record in normalize_thread_history(
                    processing,
                    target.redactions,
                    immutable=bool(digest_value),
                    source_sha256=digest_value,
                ):
                    record["provenance"].update(
                        {
                            "original_source_file_ref": corpus.hash_ref(
                                "file", str(path)
                            ),
                            "processing_copy": snapshot["staged"],
                            "snapshot_consistency": snapshot["snapshot_consistency"],
                        }
                    )
                    target.add(record, str(path))
                    if snapshot.get("kept_path"):
                        target.db.execute(
                            "INSERT OR IGNORE INTO record_origins VALUES(?,?)",
                            (record["conversation_id"], snapshot["kept_path"]),
                        )
                if digest_value:
                    target.db.execute(
                        "INSERT OR REPLACE INTO completed_databases VALUES(?,?)",
                        (digest_value, str(path)),
                    )
                target.db.commit()
                report["inputs"].append({"database": str(path), **snapshot})
            print(json.dumps({"phase": path.name, **target.counts}), flush=True)
        # The late rescue importer merges every saved baseline event, including
        # older events from sessions that also have a current native file.
        from agent_me_saved_work import iter_saved_work

        for record, origin in iter_saved_work(
            args.home, args.lacie, args.vault, args.repo
        ):
            target.add(record, origin)
        report.update(target.finish())
        report["completed"] = True
        report["redactions"] = dict(target.redactions.counts)
        report["kit_redactions"] = dict(redactor.counts)
    finally:
        descriptor = os.open(report_path, os.O_CREAT | os.O_TRUNC | os.O_WRONLY, 0o600)
        with os.fdopen(descriptor, "w") as handle:
            json.dump(report, handle, indent=2)
    print(
        json.dumps(
            {
                "completed": True,
                "index": report["index"],
                "counts": report["counts"],
                "sha256": report["sha256"],
                "bytes": report["bytes"],
            }
        ),
        flush=True,
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--home", type=Path, default=Path.home())
    parser.add_argument(
        "--repo", type=Path, default=Path(__file__).resolve().parents[1]
    )
    parser.add_argument("--lacie", type=Path, default=Path("/Volumes/LaCie"))
    parser.add_argument(
        "--history-kit", type=Path, default=Path.home() / "ai-history-kit"
    )
    parser.add_argument("--vault", type=Path, default=Path("/Volumes/AI History Vault"))
    parser.add_argument(
        "--resume", action="store_true", help="continue an unattached candidate build"
    )
    parser.add_argument("--output", type=Path, required=True)
    run(parser.parse_args())


if __name__ == "__main__":
    main()
