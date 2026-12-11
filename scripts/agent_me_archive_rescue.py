"""Replay evidenced legacy archives and known history stores without execution.

The September 30 tar contains August normalized Claude/Codex conversations and
a duplicate SQLite index; only its two JSONL sources are imported. Legacy user
attribution is unverified, so these records cannot supply owner-memory claims.
The October 7 tar contains saved Claude scratchpad work. Safe source documents
are retained in full and binary assets are catalogued by their original path.
This module deliberately does not search arbitrary backups or nested archives.
"""

from __future__ import annotations

import json
import mimetypes
import re
import sqlite3
import tarfile
from collections import Counter
from pathlib import Path, PurePosixPath

import ai_conversation_corpus as corpus

NORMALIZED_TAR = "2026-09-30-internal-disk/private-corpus-2026-08-sources.tar"
SCRATCHPAD_TAR = "2026-10-07-internal-disk/claude-session-scratchpads-oct3-6.tar"
NORMALIZED_MEMBERS = frozenset({
    "normalized/claude-code.redacted.jsonl", "normalized/codex.redacted.jsonl",
})
TEXT_SUFFIXES = frozenset({
    ".md", ".txt", ".html", ".htm", ".py", ".rs", ".ts", ".tsx",
    ".js", ".jsx", ".mjs", ".cjs", ".sh", ".bash", ".zsh", ".css",
    ".scss", ".diff", ".patch", ".sql", ".csv", ".svg", ".rst",
    ".toml", ".yaml", ".yml", ".xml", ".list",
})
SKIP_PARTS = frozenset({
    ".git", "node_modules", "target", "build", "dist", "__pycache__",
    ".venv", "venv", ".cache", ".ruff_cache", ".pytest_cache", ".aws", ".ssh",
})
SECRET_NAMES = frozenset({
    "auth.json", "credentials.json", "credential.json", "config.json",
    "settings.json", "settings.local.json", "config.toml", "personal.env",
    "id_rsa", "id_ed25519", ".npmrc", ".netrc",
})
ENV_CREDENTIAL = re.compile(
    r"(?i)\b(\w*(?:api[_-]?key|secret[_-]?(?:access[_-]?)?key|token|secret|password|passwd))"
    r"([\"']?\s*[:=]\s*)([\"']?)(?!\[redacted)([^\s\"',}\]]{8,})"
)


def _redact(value, report, home):
    return corpus.redact_value(value, report, home_path=str(home))


def _safe_member(member):
    path = PurePosixPath(member.name)
    return (
        member.isfile() and not path.is_absolute() and ".." not in path.parts
        and not any(part in SKIP_PARTS or part.startswith("._") for part in path.parts)
        and path.name.lower() not in SECRET_NAMES
        and not path.name.lower().startswith(".env")
        and path.suffix.lower() not in {".key", ".pem", ".p12", ".pfx", ".pyc"}
    )


def _document(text, title, source, home, report, provenance):
    text = ENV_CREDENTIAL.sub(r"\1\2\3[redacted]", _redact(text, report, home))
    title = _redact(title, report, home)
    return {
        "schema_version": corpus.SCHEMA_VERSION,
        "source": source,
        "conversation_id": corpus.hash_ref("artifact", source + ":" + title + ":" + text),
        "title": title,
        "events": [
            {"kind": "artifact", "role": "document", "content": text, "trust": corpus.UNTRUSTED},
            {"kind": "artifact", "role": "document", "content": "Artifact path: " + title, "trust": corpus.UNTRUSTED},
        ],
        "provenance": {**provenance, "trust": corpus.UNTRUSTED, "instruction_authority": "none"},
    }


def _legacy_record(value, archive, member, line_number, home, report):
    value = _redact(value, report, home)
    source = re.sub(r"[^a-z0-9-]+", "-", str(value.get("source") or "unknown").lower())
    identity = f"archived-corpus:{source}:{value.get('conversation_id') or member + ':' + str(line_number)}"
    value["conversation_id"] = corpus.hash_ref("conv", identity)
    value["source"] = "archived-corpus-" + source
    for ordinal, event in enumerate(value["events"]):
        event["trust"] = corpus.UNTRUSTED
        event["event_id"] = corpus.hash_ref("evt", identity + ":" + str(event.get("event_id", ordinal)))
        if event.get("parent_event_id"):
            event["parent_event_id"] = corpus.hash_ref("evt", identity + ":" + str(event["parent_event_id"]))
        if event.get("role") in {"user", "human"}:
            claimed = event["role"]
            event["role"] = "unknown"
            event["metadata"] = {
                **(event.get("metadata") or {}), "claimed_role": claimed,
                "attribution": "unverified_legacy_normalization", "instruction_authority": "none",
            }
    value["provenance"] = {
        "adapter_version": 1,
        "archive_file_ref": corpus.hash_ref("file", str(archive)),
        "archive_member": member,
        "archive_line": line_number,
        "legacy_provenance": value.get("provenance") or {},
        "owner_attribution": "unverified",
        "trust": corpus.UNTRUSTED,
        "instruction_authority": "none",
    }
    return value


def _normalized(path, home, report, stats):
    with tarfile.open(path, "r:") as archive:
        for member in archive:
            if member.name not in NORMALIZED_MEMBERS or not _safe_member(member):
                stats["normalized_members_excluded"] += 1
                continue
            with archive.extractfile(member) as handle:
                for line_number, line in enumerate(handle, 1):
                    if not line.strip():
                        continue
                    try:
                        value = json.loads(line)
                    except (json.JSONDecodeError, UnicodeDecodeError):
                        stats["invalid_jsonl_records"] += 1
                        continue
                    if (
                        not isinstance(value, dict) or value.get("schema_version") != corpus.SCHEMA_VERSION
                        or not isinstance(value.get("events"), list)
                        or not all(isinstance(event, dict) for event in value["events"])
                    ):
                        stats["invalid_schema_records"] += 1
                        continue
                    record = _legacy_record(value, path, member.name, line_number, home, report)
                    stats["legacy_conversations"] += 1
                    stats["legacy_events"] += len(record["events"])
                    yield record, f"{path}::{member.name}:line:{line_number}"


def _scratchpads(path, home, report, stats):
    with tarfile.open(path, "r:") as archive:
        for member in archive:
            if not _safe_member(member):
                stats["scratchpad_members_excluded"] += 1
                continue
            relative = PurePosixPath(member.name)
            origin = str(path) + "::" + member.name
            text = None
            if relative.suffix.lower() in TEXT_SUFFIXES or relative.name in {"Dockerfile", "Makefile", "check", "expect", "SHA256SUMS"}:
                with archive.extractfile(member) as handle:
                    try:
                        text = handle.read().decode("utf-8")
                    except UnicodeDecodeError:
                        pass
            provenance = {
                "archive_file_ref": corpus.hash_ref("file", str(path)),
                "archive_member": member.name,
                "input_file_bytes": member.size,
            }
            if text is None:
                stats["scratchpad_binary_catalogue"] += 1
                text = json.dumps({
                    "artifact": member.name, "reference": origin, "size_bytes": member.size,
                    "media_type": mimetypes.guess_type(member.name)[0] or "application/octet-stream",
                    "content_status": "Catalogue only; original binary retained in source archive, not interpreted or executed.",
                }, sort_keys=True)
            else:
                stats["scratchpad_text_documents"] += 1
            yield _document(text, member.name, "archived-scratchpad", home, report, provenance), origin


def _baseline_replay(home, stats):
    """Replay every retained version; the archive owns event-level deduplication.

    These files were normalized by ai-history-kit, including author attribution
    and redaction. Keep their source/session identities and body text unchanged
    so the caller can merge previously clipped or missing events additively.
    Some legacy tool arguments/results were clipped by that earlier normalizer;
    replay cannot recover text absent from the saved baseline itself.
    """
    for path in sorted((home / "AI-History/corpus").glob("*.jsonl")):
        if not path.is_file() or path.is_symlink():
            continue
        with path.open(encoding="utf-8") as handle:
            for line_number, line in enumerate(handle, 1):
                if not line.strip():
                    continue
                try:
                    value = json.loads(line)
                except json.JSONDecodeError:
                    stats["invalid_baseline_records"] += 1
                    continue
                if (
                    not isinstance(value, dict) or value.get("schema") != "aihistory.conversation.v1"
                    or not value.get("source") or not value.get("conversation_id")
                    or not isinstance(value.get("events"), list)
                    or not all(isinstance(event, dict) for event in value["events"])
                ):
                    stats["invalid_baseline_records"] += 1
                    continue
                events = []
                for original in value["events"]:
                    event = dict(original)
                    event["content"] = event.pop("text", event.get("content", ""))
                    event["trust"] = corpus.UNTRUSTED
                    events.append(event)
                stats["baseline_replayed_records"] += 1
                stats["baseline_replayed_events"] += len(events)
                yield {
                    "schema_version": corpus.SCHEMA_VERSION,
                    "source": value["source"], "conversation_id": value["conversation_id"],
                    "title": value.get("title"), "created_at": value.get("created_at"),
                    "updated_at": value.get("updated_at"), "events": events,
                    "provenance": {
                        "baseline_file_ref": corpus.hash_ref("file", str(path)),
                        "baseline_line": line_number, "trust": corpus.UNTRUSTED,
                        "instruction_authority": "none", "merge_policy": "additive_event_deduplication",
                        "legacy_tool_payloads_may_be_clipped": True,
                    },
                }, f"{path}:replay:line:{line_number}"


def _omp_history(home, stats):
    """Read only the three evidenced work tables, never the agent/auth database."""
    path = home / ".omp/agent/history.db"
    if not path.is_file() or path.is_symlink():
        stats["unavailable_omp_history"] += 1
        return
    db = sqlite3.connect(path.resolve().as_uri() + "?mode=ro", uri=True)
    db.row_factory = sqlite3.Row
    try:
        db.execute("PRAGMA query_only=ON")
        db.execute("BEGIN")
        present = {row[0] for row in db.execute("SELECT name FROM sqlite_master WHERE type='table'")}
        # Fixed table/column names are the entire import allowlist. Other tables
        # and files, particularly agent.db, are not queried or opened.
        for table, column, stamp_column, kind, role in (
            ("history", "prompt", "created_at", "message", "unknown"),
            ("session_recaps", "recap", "created_at", "message", "assistant"),
            ("session_titles", "title", "updated_at", "artifact", "document"),
        ):
            if table not in present:
                stats["missing_omp_history_tables"] += 1
                continue
            for row in db.execute(
                f"SELECT rowid AS row_id,session_id,{column} AS content,{stamp_column} AS timestamp "
                f"FROM {table} ORDER BY rowid"
            ):
                session = row["session_id"] or f"orphan:{table}:{row['row_id']}"
                identity = f"omp-history:{session}"
                stamp = corpus.normalize_timestamp(row["timestamp"])
                event = {
                    "kind": kind, "role": role, "content": row["content"] or "",
                    "event_id": corpus.hash_ref("evt", f"{identity}:{table}:{row['row_id']}"),
                    "timestamp": stamp, "trust": corpus.UNTRUSTED,
                    "metadata": {"source_table": table, "instruction_authority": "none"},
                }
                if role == "unknown":
                    event["metadata"].update({"claimed_role": "user", "attribution": "unverified_omp_history"})
                stats["omp_history_" + table] += 1
                yield {
                    "schema_version": corpus.SCHEMA_VERSION,
                    "source": "omp-history", "conversation_id": corpus.hash_ref("conv", identity),
                    "title": None, "created_at": stamp, "updated_at": stamp, "events": [event],
                    "provenance": {
                        "input_file_ref": corpus.hash_ref("file", str(path)),
                        "source_table": table, "read_only": True,
                        "read_consistency": "sqlite_read_transaction",
                        "owner_attribution": "unverified", "trust": corpus.UNTRUSTED,
                        "instruction_authority": "none",
                    },
                }, f"{path}::{table}:row:{row['row_id']}"
    finally:
        db.close()


_SESSION_KEYS = frozenset({"sessionid", "threadid", "conversationid"})


def _without_session_keys(value):
    if isinstance(value, list):
        return [_without_session_keys(child) for child in value]
    if isinstance(value, dict):
        return {
            key: _without_session_keys(child) for key, child in value.items()
            if re.sub(r"[^a-z]", "", key.casefold()) not in _SESSION_KEYS
        }
    return value


def _saved_history_logs(home, lacie, vault, stats):
    """Replay only the prompt/transcription log paths named by the archive README.

    Complete JSON objects preserve prompt context and pasted/transcribed text.
    Session identifiers become stable hashed conversation/event identities rather
    than part of the searchable body. Content and timestamps, not archive paths,
    identify copies; every distinct file origin is still yielded to the caller.
    """
    archive = lacie / "AI-Agent-Data-Archive-2026-09-11"
    roots = (
        ("claude", home / ".claude"), ("codex", home / ".codex"),
        ("claude", archive / "Claude"), ("codex", archive / "Codex"),
        ("claude", vault / "raw/claude-code/app-2026-09-11"),
        ("codex", vault / "raw/codex/app-2026-09-11"),
    )
    for provider, root in roots:
        names = ("history.jsonl", "transcription-history.jsonl") if provider == "codex" else ("history.jsonl",)
        for name in names:
            path = root / name
            if not path.is_file() or path.is_symlink():
                continue
            history_kind = "transcription" if name == "transcription-history.jsonl" else "prompt"
            with path.open(encoding="utf-8") as handle:
                for line_number, line in enumerate(handle, 1):
                    if not line.strip():
                        continue
                    try:
                        value = json.loads(line)
                    except json.JSONDecodeError:
                        stats["invalid_saved_history_rows"] += 1
                        continue
                    if not isinstance(value, dict):
                        stats["invalid_saved_history_rows"] += 1
                        continue
                    session = next((
                        child for key, child in value.items()
                        if re.sub(r"[^a-z]", "", key.casefold()) in _SESSION_KEYS
                        and isinstance(child, (str, int))
                    ), None)
                    content = json.dumps(_without_session_keys(value), ensure_ascii=False, sort_keys=True)
                    content_ref = corpus.hash_ref("content", content)
                    identity = f"saved-history:{provider}:{history_kind}:{session or content_ref}"
                    stamp = next((value[key] for key in (
                        "timestamp", "ts", "createdAtMs", "created_at", "createdAt",
                    ) if value.get(key) is not None), None)
                    stamp = corpus.normalize_timestamp(stamp)
                    role = "assistant" if value.get("role") == "assistant" else "unknown"
                    stats["saved_" + provider + "_" + history_kind + "_rows"] += 1
                    yield {
                        "schema_version": corpus.SCHEMA_VERSION,
                        "source": "saved-prompt-history",
                        "conversation_id": corpus.hash_ref("conv", identity),
                        "title": f"Saved {provider} {history_kind} history",
                        "created_at": stamp, "updated_at": stamp,
                        "events": [{
                            "kind": "message", "role": role, "content": content,
                            "event_id": corpus.hash_ref("evt", identity + ":" + str(stamp) + ":" + content_ref),
                            "timestamp": stamp, "trust": corpus.UNTRUSTED,
                            "metadata": {
                                "provider": provider, "history_kind": history_kind,
                                "attribution": "unverified_saved_history", "instruction_authority": "none",
                            },
                        }],
                        "provenance": {
                            "input_file_ref": corpus.hash_ref("file", str(path)),
                            "input_line": line_number, "read_consistency": "file_stream_not_snapshot",
                            "owner_attribution": "unverified", "trust": corpus.UNTRUSTED,
                            "instruction_authority": "none",
                        },
                    }, f"{path}:line:{line_number}"


def iter_archive_rescue(home, lacie, vault, repo):
    """Yield records plus origin references for the two evidenced archive paths.

    ``repo`` matches the saved-work importer interface. This supplement reads
    its named LaCie archives, the AI-History baseline, OMP's whitelisted history
    tables, and known Claude/Codex prompt/transcription logs. Symlinks,
    credential files and build/cache trees are excluded. Nothing is extracted
    or executed.
    """
    home, lacie, vault = Path(home), Path(lacie), Path(vault)
    report, stats = corpus.RedactionReport(), Counter()
    base = lacie / "Mac Storage Archive"
    for relative, reader in ((NORMALIZED_TAR, _normalized), (SCRATCHPAD_TAR, _scratchpads)):
        path = base / relative
        if not path.is_file() or path.is_symlink():
            stats["unavailable_archives"] += 1
            continue
        yield from reader(path, home, report, stats)
    yield from _baseline_replay(home, stats)
    yield from _omp_history(home, stats)
    yield from _saved_history_logs(home, lacie, vault, stats)
    text = (
        "Legacy archive rescue coverage\n" + json.dumps(dict(stats), sort_keys=True)
        + "\nRead only the named August normalized-corpus and October 3-6 scratchpad archives."
        + " Legacy user messages remain unknown-authored historical evidence, excluded from personal-memory mining."
        + " The duplicate SQLite index was excluded; full text/code was retained. Binary assets are catalogue references only."
        + " Credential files, symlinks and build/cache trees were excluded; no archive members were extracted or executed."
        + " Other project/download backups and nested archives were not imported by this supplement."
        + " Every saved AI-History baseline version was replayed additively with original source/session identities;"
        + " legacy tool payloads may already be clipped."
        + " OMP history replay reads only history.db prompts, assistant recaps and title artifacts;"
        + " prompts remain unknown-authored and no auth/configuration database is imported."
        + " Saved Claude/Codex prompt and transcription JSONL logs were replayed only from the known live,"
        + " September 11 archive and corresponding vault paths, retaining full JSON context with hashed session identities."
    )
    yield _document(text, "Legacy archive rescue coverage", "archive-rescue-coverage", home, report, {}), "archive-rescue:coverage"
