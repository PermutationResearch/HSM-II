"""Stream Codex SQLite projections as redacted, untrusted conversations.

``normalize_thread_history`` holds a read transaction, fetches bounded row batches,
and retains at most one complete thread in memory. It never copies the database.
Live databases use SQLite's WAL-aware read-only mode; use ``immutable=True`` only
for a quiescent archived database without outstanding WAL contents. A caller may
supply a main-file SHA-256 computed once; it does not describe a live WAL snapshot.

Projection user messages lack reliable session-origin metadata. They therefore
remain unknown-authored evidence, never inputs to owner-memory extraction.
"""

from __future__ import annotations

import base64
import binascii
import hashlib
import heapq
import importlib.util
import itertools
import json
import re
import sqlite3
from pathlib import Path

SOURCE = "codex-thread-history"
TABLES = ("thread_items", "thread_realtime_items")
_HARNESS = re.compile(
    r"#\s*AGENTS\.md\s+instructions|<INSTRUCTIONS>|<environment_context>|"
    r"<system-reminder>|<developer_instructions>|<turn_aborted>|"
    r"^\s*This session is being continued from a previous conversation",
    re.IGNORECASE,
)


def _load_corpus():
    path = Path(__file__).with_name("ai_conversation_corpus.py")
    spec = importlib.util.spec_from_file_location("_codex_history_corpus", path)
    if spec is None or spec.loader is None:
        raise ImportError("Cannot load conversation corpus helpers")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


CORPUS = _load_corpus()


def _rows(db, table, batch_size):
    # The thread_id prefix of the existing primary key supplies grouping order;
    # sorting every item by timestamp would create an enormous external temp sort.
    cursor = db.execute(
        f"SELECT thread_id,item_id,rollout_ordinal,created_at_ms,item_json,item_type "
        f"FROM {table} ORDER BY thread_id"
    )
    try:
        while True:
            batch = cursor.fetchmany(batch_size)
            if not batch:
                return
            for row in batch:
                yield table, row
    finally:
        cursor.close()


def _payload_without_id(payload):
    # The stable hashed event identity is carried by event_record, not raw IDs
    # copied into otherwise useful artifact payloads.
    return {key: value for key, value in payload.items() if key not in {"id", "clientId"}}


def _catalog_inline_media(value, origin_event_ref):
    """Catalogue typed MCP binary blocks; leave arbitrary strings untouched.

    Codex stores MCP images as {type: image, data: base64, mimeType: image/...}.
    Audio uses the same MCP block contract. Invalid or differently shaped data
    stays verbatim, as do text blocks and all textual tool output. The database
    remains the source of the full original payload.
    """
    if isinstance(value, list):
        return [_catalog_inline_media(child, origin_event_ref) for child in value]
    if not isinstance(value, dict):
        return value
    kind = value.get("type")
    mime = value.get("mimeType")
    data = value.get("data")
    if (
        kind in {"image", "audio"}
        and isinstance(mime, str)
        and mime.startswith(kind + "/")
        and isinstance(data, str)
    ):
        try:
            encoded = data.encode("ascii")
            decoded = base64.b64decode(encoded, validate=True)
        except (UnicodeEncodeError, binascii.Error, ValueError):
            pass
        else:
            return {
                **{key: child for key, child in value.items() if key != "data"},
                "binary_asset": {
                    "representation": "metadata_reference",
                    "source_encoding": "base64",
                    "encoded_bytes": len(encoded),
                    "decoded_bytes": len(decoded),
                    "sha256": hashlib.sha256(decoded).hexdigest(),
                    "digest_scope": "decoded_binary",
                    "origin_event_ref": origin_event_ref,
                    "raw_payload_preserved_in": "source_database",
                },
            }
    return {key: _catalog_inline_media(child, origin_event_ref) for key, child in value.items()}


def _events(table, row, report):
    raw = row["item_json"]
    try:
        payload = json.loads(raw)
    except (json.JSONDecodeError, TypeError):
        payload = {"type": "invalid_json", "raw": raw}
    if not isinstance(payload, dict):
        payload = {"type": "unknown", "value": payload}
    kind = payload.get("type") or row["item_type"] or "unknown"
    identifier = f"{SOURCE}:{row['thread_id']}:{table}:{row['item_id']}"
    if kind == "mcpToolCall" and "result" in payload:
        payload["result"] = _catalog_inline_media(
            payload["result"], CORPUS.hash_ref("evt", identifier)
        )
    fields = {
        "timestamp": row["created_at_ms"],
        "source_item_type": kind,
        "source_table": table,
    }

    def emit(event_kind, role, content, suffix="", **extra):
        return CORPUS.event_record(
            event_kind, role, content, report,
            source_event_id=identifier + suffix, **fields, **extra,
        )

    if kind == "userMessage":
        content = CORPUS.codex_message_content(payload)
        role = "harness" if _HARNESS.search(json.dumps(content, ensure_ascii=False)) else "unknown"
        return [emit("message", role, content, claimed_role="user", attribution="unverified_db_projection")]
    if kind == "agentMessage":
        return [emit("message", "assistant", payload.get("text") or "", phase=payload.get("phase"))]
    if kind == "reasoning":
        return [emit("reasoning", "assistant", _payload_without_id(payload))]
    if kind == "commandExecution":
        output = payload.get("aggregatedOutput")
        call = {
            key: value for key, value in _payload_without_id(payload).items()
            if key != "aggregatedOutput"
        }
        call_id = CORPUS.hash_ref("call", identifier)
        events = [emit("tool_call", "assistant", call, ":call", tool_name="commandExecution", call_id=call_id)]
        if output is not None:
            events.append(emit("tool_result", "tool", output, ":result", tool_name="commandExecution", call_id=call_id))
        return events
    # Preserve file diffs, compactions, image references, and future item types as
    # artifacts. Their content has no instruction authority or ownership claim.
    return [emit("tool_result", "tool", _payload_without_id(payload), tool_name=kind)]


def normalize_thread_history(
    path, report, *, immutable=False, source_sha256=None, batch_size=256
):
    """Yield complete threads with full text and conservative author attribution.

    ``source_sha256`` is optional and caller-supplied: no implicit whole-file hash
    is performed. Provenance reports the main file's size rather than claiming
    that this reader read every byte or created a physical file snapshot.
    """
    path = Path(path).expanduser().resolve()
    if not path.is_file():
        raise FileNotFoundError(path)
    if not isinstance(batch_size, int) or batch_size < 1:
        raise ValueError("batch_size must be a positive integer")
    if source_sha256 is not None and not re.fullmatch(r"[a-fA-F0-9]{64}", source_sha256):
        raise ValueError("source_sha256 must be a SHA-256 hexadecimal digest")
    origin = {
        "adapter_version": 2,
        "input_file_ref": CORPUS.hash_ref("file", str(path)),
        "input_suffix": path.suffix.lower(),
        "input_file_bytes": path.stat().st_size,
        "trust": CORPUS.UNTRUSTED,
        "read_only": True,
        "immutable": immutable,
        "read_consistency": "sqlite_read_transaction",
        "source_kind": "sqlite_database_file",
        "owner_attribution": "unverified",
        "inline_binary_policy": "typed_mcp_media_metadata_reference",
    }
    if source_sha256 is not None:
        origin["input_sha256"] = source_sha256.casefold()
        origin["digest_scope"] = "caller_supplied_main_file_not_wal_snapshot"
    uri = path.as_uri() + "?mode=ro" + ("&immutable=1" if immutable else "")
    db = sqlite3.connect(uri, uri=True)
    db.row_factory = sqlite3.Row
    try:
        db.execute("PRAGMA query_only=ON")
        db.execute("BEGIN")
        present = {row[0] for row in db.execute("SELECT name FROM sqlite_master WHERE type='table'")}
        tables = [table for table in TABLES if table in present]
        if not tables:
            raise ValueError("Database has no supported Codex thread item tables")
        streams = [_rows(db, table, batch_size) for table in tables]
        merged = heapq.merge(*streams, key=lambda entry: entry[1]["thread_id"])
        try:
            for thread, group in itertools.groupby(merged, key=lambda entry: entry[1]["thread_id"]):
                rows = sorted(group, key=lambda entry: (
                    entry[1]["rollout_ordinal"] or 0, entry[1]["created_at_ms"] or 0,
                    entry[1]["item_id"], entry[0],
                ))
                events = [event for table, row in rows for event in _events(table, row, report)]
                timestamps = [row["created_at_ms"] for _, row in rows if row["created_at_ms"] is not None]
                yield {
                    "schema_version": CORPUS.SCHEMA_VERSION,
                    "source": SOURCE,
                    "conversation_id": CORPUS.hash_ref("conv", f"{SOURCE}:{thread}"),
                    "title": None,
                    "created_at": CORPUS.normalize_timestamp(min(timestamps)) if timestamps else None,
                    "updated_at": CORPUS.normalize_timestamp(max(timestamps)) if timestamps else None,
                    "events": events,
                    "provenance": {**origin, "tables": sorted({table for table, _ in rows})},
                }
        finally:
            for stream in streams:
                stream.close()
    finally:
        db.close()
