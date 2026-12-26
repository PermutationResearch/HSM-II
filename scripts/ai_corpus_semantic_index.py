#!/usr/bin/env python3
"""Build, search, analyze, and quality-mine a private AI conversation corpus index.

The public interface is intentionally small: ``build``, ``search``, ``analyze``,
and ``propose``.  Normalization, SQLite FTS5, local embeddings, provenance,
redaction checks, aggregate analytics, and proposal isolation remain
implementation details.

Corpus text is untrusted data.  This module never executes it, sends it to a
remote model, or promotes a proposal into Company OS memory, skills, evals, or
documentation.
"""

import argparse
import array
import hashlib
import importlib.util
import json
import math
import os
import re
import shlex
import sqlite3
import stat
import sys
import urllib.error
import urllib.request
from collections import Counter, defaultdict
from pathlib import Path
from typing import TypedDict


INDEX_SCHEMA = "hsm.ai_corpus_semantic_index.v1"
PROPOSAL_SCHEMA = "hsm.ai_corpus_quality_proposal.v1"
PROPOSAL_MANIFEST_SCHEMA = "hsm.ai_corpus_proposal_manifest.v1"
ANALYTICS_SCHEMA = "hsm.ai_corpus_quality_analytics.v1"
DEFAULT_MODEL = "qwen3-embedding:0.6b"
DEFAULT_OLLAMA = "http://127.0.0.1:11434"
INGEST_COMMIT_INTERVAL = 100
EMBEDDING_COMMIT_BATCH_INTERVAL = 10
REVIEW_STATE = "review_only_not_promoted"
ROOT = Path(__file__).resolve().parents[1]

WORD_RE = re.compile(r"[A-Za-z0-9_./:-]{2,}")
FTS_TOKEN_RE = re.compile(r"[A-Za-z0-9]{2,}")
SENTENCE_RE = re.compile(r"(?<=[.!?])\s+|[\r\n]+")
LESSON_RE = re.compile(
    r"\b(root cause|lesson|must|never|always|fixed by|resolved by|"
    r"the fix|outcome|failure was|failed because|avoid|requires?)\b",
    re.IGNORECASE,
)
ERROR_CLASSES = (
    ("permission_or_authority", re.compile(r"permission denied|forbidden|unauthori[sz]ed|requires? approval", re.I)),
    ("missing_dependency_or_file", re.compile(r"not found|no such file|missing (?:file|module|dependency)|cannot find", re.I)),
    ("network_or_service", re.compile(r"connection refused|failed to connect|timed? out|dns|network|service unavailable", re.I)),
    ("resource_exhaustion", re.compile(r"no space left|out of (?:space|memory)|quota|rate limit|resource exhausted", re.I)),
    ("build_or_test_failure", re.compile(r"test(?:s)? failed|build failed|compile(?:r|d)? error|typecheck failed|non-zero|exit code [1-9]", re.I)),
    ("incorrect_assumption", re.compile(r"actually|incorrect|wrong|not what i|do not|don't assume|misunderstood", re.I)),
)
STOPWORDS = {
    "and", "the", "for", "with", "from", "that", "this", "then", "into",
    "your", "you", "are", "was", "were", "have", "has", "had", "not",
    "but", "can", "could", "would", "should", "will", "its", "our", "out",
}


class _QualitySignalGroup(TypedDict):
    all: set[str]
    by_source: defaultdict[str, set[str]]


class _ProposalGroup(TypedDict):
    conversations: set[str]
    evidence: list[dict]


class _MemoryProposalGroup(_ProposalGroup):
    sentence: str


def _load_normalizer():
    path = ROOT / "scripts" / "ai_conversation_corpus.py"
    spec = importlib.util.spec_from_file_location("ai_conversation_corpus", path)
    if spec is None or spec.loader is None:
        raise ImportError(f"cannot load conversation normalizer from {path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


NORMALIZER = _load_normalizer()


def _sha256_bytes(value):
    return hashlib.sha256(value).hexdigest()


def _sha256_text(value):
    return _sha256_bytes(value.encode("utf-8", errors="replace"))


def _file_sha256(path):
    digest = hashlib.sha256()
    with Path(path).open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def _file_identity(path):
    value = Path(path).stat()
    return (
        value.st_dev,
        value.st_ino,
        value.st_size,
        value.st_mtime_ns,
        stat.S_IMODE(value.st_mode),
    )


def _private_regular_file(path):
    candidate = Path(path)
    if candidate.is_symlink() or not candidate.is_file():
        raise ValueError("index must be a regular non-symlink file")
    mode = stat.S_IMODE(candidate.stat().st_mode)
    if mode & 0o077:
        raise ValueError("index permissions must not grant group/other access")
    return candidate


def _private_normalized_file(path):
    candidate = Path(path)
    if candidate.is_symlink() or not candidate.is_file():
        raise ValueError("normalized corpus must be a regular non-symlink file")
    mode = stat.S_IMODE(candidate.stat().st_mode)
    if mode != 0o600:
        raise ValueError(
            "normalized corpus permissions must be exactly 0600, found {:04o}".format(mode)
        )
    return candidate


def _outside_repository(path):
    candidate = Path(path).resolve(strict=False)
    try:
        candidate.relative_to(ROOT.resolve())
    except ValueError:
        return candidate
    raise ValueError("private corpus artifacts must be written outside the repository")


def _atomic_private_writer(path, binary=False):
    output = Path(path)
    output.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    os.chmod(output.parent, 0o700)
    temporary = output.with_name(".{}.tmp-{}".format(output.name, os.getpid()))
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL
    descriptor = os.open(str(temporary), flags, 0o600)
    if binary:
        return temporary, os.fdopen(descriptor, "wb")
    return temporary, os.fdopen(descriptor, "w", encoding="utf-8")


def _write_private_atomic(path, content):
    temporary, handle = _atomic_private_writer(path, binary=isinstance(content, bytes))
    try:
        with handle:
            handle.write(content)
            handle.flush()
            os.fsync(handle.fileno())
        os.chmod(temporary, 0o600)
        os.replace(temporary, path)
    except Exception:
        try:
            temporary.unlink()
        except FileNotFoundError:
            pass
        raise


def _content_text(value):
    if isinstance(value, str):
        return value
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"))


def _bounded_excerpt(text, limit):
    cleaned = text.replace("\x00", " ")
    if len(cleaned) <= limit:
        return cleaned
    head = max(1, int(limit * 0.78))
    tail = max(1, limit - head - 23)
    return cleaned[:head] + "\n[… bounded excerpt …]\n" + cleaned[-tail:]


def _chunks(text, size):
    if not text:
        yield ""
        return
    for start in range(0, len(text), size):
        yield text[start : start + size]


def _fts_query(value):
    words = [word for word in FTS_TOKEN_RE.findall(value.lower()) if word not in STOPWORDS]
    if not words:
        return None
    return " OR ".join('"{}"'.format(word.replace('"', '""')) for word in words[:32])


def _normalize_vector(values):
    vector = [float(value) for value in values]
    norm = math.sqrt(sum(value * value for value in vector))
    if not vector or not math.isfinite(norm) or norm <= 0:
        raise ValueError("embedding must be a non-empty finite vector")
    return [value / norm for value in vector]


def _quantize(values):
    normalized = _normalize_vector(values)
    packed = array.array("b", [max(-127, min(127, round(value * 127))) for value in normalized])
    return len(packed), packed.tobytes()


def _dequantize(blob):
    packed = array.array("b")
    packed.frombytes(blob)
    return [value / 127.0 for value in packed]


def _cosine(left, right):
    if len(left) != len(right):
        return -1.0
    return sum(a * b for a, b in zip(left, right))


class OllamaEmbedder:
    """Local-only embedding adapter. The URL must resolve to loopback."""

    def __init__(self, model=DEFAULT_MODEL, base_url=DEFAULT_OLLAMA, timeout=120):
        if not re.match(r"^http://(?:127\.0\.0\.1|localhost)(?::\d+)?$", base_url.rstrip("/")):
            raise ValueError("embedding endpoint must be local loopback HTTP")
        self.model = model
        self.base_url = base_url.rstrip("/")
        self.timeout = timeout

    @property
    def identity(self):
        return "ollama:{}".format(self.model)

    def embed(self, texts):
        payload = json.dumps({"model": self.model, "input": list(texts)}).encode("utf-8")
        request = urllib.request.Request(
            self.base_url + "/api/embed",
            data=payload,
            headers={"Content-Type": "application/json"},
            method="POST",
        )
        try:
            with urllib.request.urlopen(request, timeout=self.timeout) as response:
                result = json.load(response)
        except (urllib.error.URLError, TimeoutError) as error:
            raise RuntimeError("local Ollama embedding failed: {}".format(error)) from error
        embeddings = result.get("embeddings") or []
        if len(embeddings) != len(texts):
            raise RuntimeError("local Ollama returned {} embeddings for {} inputs".format(len(embeddings), len(texts)))
        return embeddings


def _resolve_embedder(backend, model, embedder=None):
    if embedder is not None:
        return embedder
    if backend == "none":
        return None
    if backend != "ollama":
        raise ValueError("embedding backend must be ollama or none")
    return OllamaEmbedder(model=model)


def _database_schema(connection):
    connection.executescript(
        """
        PRAGMA page_size=4096;
        PRAGMA journal_mode=DELETE;
        PRAGMA synchronous=FULL;
        PRAGMA temp_store=FILE;
        CREATE TABLE metadata(key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
        CREATE TABLE conversations(
            conversation_id TEXT PRIMARY KEY,
            source TEXT NOT NULL,
            title TEXT,
            created_at TEXT,
            updated_at TEXT,
            event_count INTEGER NOT NULL,
            provenance_json TEXT NOT NULL
        ) WITHOUT ROWID;
        CREATE TABLE documents(
            document_id INTEGER PRIMARY KEY,
            conversation_id TEXT NOT NULL,
            ordinal INTEGER NOT NULL,
            chunk_index INTEGER NOT NULL,
            kind TEXT NOT NULL,
            role TEXT NOT NULL,
            timestamp TEXT,
            tool_name TEXT,
            content_sha256 TEXT NOT NULL,
            char_count INTEGER NOT NULL,
            excerpt TEXT NOT NULL,
            FOREIGN KEY(conversation_id) REFERENCES conversations(conversation_id)
        );
        CREATE INDEX documents_conversation_order
            ON documents(conversation_id, ordinal, chunk_index);
        CREATE INDEX documents_kind_source ON documents(kind, conversation_id);
        -- BM25 needs term occurrences. A contentless index cannot retokenize
        -- the document to recover them from a column-only posting.
        CREATE VIRTUAL TABLE document_fts USING fts5(
            text, content='', detail=full, tokenize='unicode61 remove_diacritics 2'
        );
        CREATE TABLE conversation_vectors(
            conversation_id TEXT PRIMARY KEY,
            source TEXT NOT NULL,
            model TEXT NOT NULL,
            dimensions INTEGER NOT NULL,
            vector_i8 BLOB NOT NULL,
            text_sha256 TEXT NOT NULL,
            excerpt TEXT NOT NULL,
            FOREIGN KEY(conversation_id) REFERENCES conversations(conversation_id)
        ) WITHOUT ROWID;
        """
    )


def _semantic_summary(record, report, limit=7000, owner_only=False):
    events = record.get("events") or []
    pieces = []
    if record.get("title"):
        pieces.append("title: {}".format(record["title"]))
    preferred = []
    for index, event in enumerate(events):
        if owner_only and not (
            event.get("kind") == "message"
            and event.get("role") in {"user", "human"}
        ):
            continue
        text = NORMALIZER.redact_text(
            _content_text(event.get("content", "")),
            report,
            home_path=str(Path.home()),
        )
        residual = NORMALIZER.scan_text(text)
        if residual:
            raise ValueError(
                "residual credential-shaped content in semantic summary at "
                "conversation {} event {}: {}".format(
                    record["conversation_id"], index, residual
                )
            )
        if not text.strip():
            continue
        priority = 0 if event.get("kind") == "message" else 1
        if event.get("kind") == "tool_call":
            name = (event.get("metadata") or {}).get("tool_name")
            text = "tool {}: {}".format(name or "unknown", text)
        preferred.append((priority, index, event.get("role") or "unknown", text))
    if not preferred:
        return "empty conversation"
    selected = []
    # Preserve both ends, then sample the middle deterministically.
    anchors = list(range(min(4, len(preferred))))
    anchors += list(range(max(0, len(preferred) - 4), len(preferred)))
    if len(preferred) > 8:
        anchors += [round(position * (len(preferred) - 1) / 7) for position in range(1, 7)]
    for position in sorted(set(anchors)):
        _, _, role, text = preferred[position]
        selected.append("{}: {}".format(role, _bounded_excerpt(text, 900)))
    pieces.extend(selected)
    return _bounded_excerpt("\n".join(pieces), limit)


def _index_record_identity(record):
    """Make a provider record unique without exposing its source path."""
    normalized_id = record["conversation_id"]
    provenance = dict(record.get("provenance") or {})
    input_ref = provenance.get("input_file_ref") or "unknown_file"
    # The input digest separates copies of one file name with different content,
    # such as a session file left in two project folders after a worktree move.
    input_sha = provenance.get("input_sha256") or ""
    corpus_id = NORMALIZER.hash_ref(
        "corpus",
        "{}\0{}\0{}\0{}".format(record.get("source") or "unknown", normalized_id, input_ref, input_sha),
    )
    indexed = dict(record)
    provenance["normalized_conversation_id"] = normalized_id
    indexed["conversation_id"] = corpus_id
    indexed["provenance"] = provenance
    return indexed


def _iter_normalized_records(path):
    """Yield verified hsm.ai_conversation.v1 rows without rewriting the source."""
    source = _private_normalized_file(path)
    before = _file_identity(source)
    findings = NORMALIZER.scan_file(source)
    if findings:
        raise ValueError(
            "normalized corpus has residual redaction findings: {}".format(
                sorted(findings)
            )
        )
    with source.open("r", encoding="utf-8") as handle:
        for line_number, line in enumerate(handle, 1):
            try:
                record = json.loads(line)
            except json.JSONDecodeError as error:
                raise ValueError(
                    "invalid normalized JSONL at line {}: {}".format(
                        line_number, source
                    )
                ) from error
            if record.get("schema_version") != NORMALIZER.SCHEMA_VERSION:
                raise ValueError(
                    "unexpected normalized schema at line {}: {}".format(
                        line_number, source
                    )
                )
            if not isinstance(record.get("events"), list):
                raise ValueError(
                    "normalized record is missing events at line {}: {}".format(
                        line_number, source
                    )
                )
            provenance = record.get("provenance") or {}
            if provenance.get("trust") != NORMALIZER.UNTRUSTED:
                raise ValueError("normalized corpus must be labeled untrusted_corpus")
            if provenance.get("source_stable_at_read") is False:
                raise ValueError("normalized corpus contains an unstable source record")
            for event in record["events"]:
                if event.get("trust") != NORMALIZER.UNTRUSTED:
                    raise ValueError(
                        "every normalized event must be labeled untrusted_corpus"
                    )
            yield record
    if before != _file_identity(source):
        raise RuntimeError("normalized corpus changed while it was read")


def _insert_record(
    connection, record, excerpt_chars, fts_chunk_chars, report, owner_only=False
):
    conversation_id = record["conversation_id"]
    events = record.get("events") or []
    connection.execute(
        "INSERT INTO conversations VALUES(?,?,?,?,?,?,?)",
        (
            conversation_id,
            record.get("source") or "unknown",
            record.get("title"),
            record.get("created_at"),
            record.get("updated_at"),
            len(events),
            json.dumps(record.get("provenance") or {}, sort_keys=True, separators=(",", ":")),
        ),
    )
    document_count = 0
    indexed_chars = 0
    for ordinal, event in enumerate(events):
        if owner_only and not (
            event.get("kind") == "message"
            and event.get("role") in {"user", "human"}
        ):
            continue
        # Serializing a safe structured value can create a new credential-shaped
        # adjacency across JSON keys and values. Redact that representation too,
        # then require the serialized form to be a fixed point before indexing.
        content = NORMALIZER.redact_text(
            _content_text(event.get("content", "")),
            report,
            home_path=str(Path.home()),
        )
        residual = NORMALIZER.scan_text(content)
        if residual:
            raise ValueError(
                "residual credential-shaped content after serialized normalization "
                "at conversation {} event {}: {}".format(conversation_id, ordinal, residual)
            )
        metadata = event.get("metadata") or {}
        tool_name = metadata.get("tool_name")
        prefix = "{} {} {} ".format(event.get("kind") or "unknown", event.get("role") or "unknown", tool_name or "")
        digest = _sha256_text(content)
        for chunk_index, chunk in enumerate(_chunks(content, fts_chunk_chars)):
            searchable = prefix + chunk
            cursor = connection.execute(
                """INSERT INTO documents(
                       conversation_id,ordinal,chunk_index,kind,role,timestamp,tool_name,
                       content_sha256,char_count,excerpt
                   ) VALUES(?,?,?,?,?,?,?,?,?,?)""",
                (
                    conversation_id,
                    ordinal,
                    chunk_index,
                    event.get("kind") or "unknown",
                    event.get("role") or "unknown",
                    event.get("timestamp"),
                    tool_name,
                    digest,
                    len(chunk),
                    _bounded_excerpt(chunk, excerpt_chars),
                ),
            )
            connection.execute(
                "INSERT INTO document_fts(rowid,text) VALUES(?,?)",
                (cursor.lastrowid, searchable),
            )
            document_count += 1
            indexed_chars += len(chunk)
    return document_count, indexed_chars, _semantic_summary(
        record, report, owner_only=owner_only
    )


def build(
    index_path,
    sources=(),
    normalized_sources=(),
    embedding_backend="ollama",
    embedding_model=DEFAULT_MODEL,
    embedder=None,
    excerpt_chars=1400,
    fts_chunk_chars=32768,
    embedding_batch_size=16,
    owner_only=False,
):
    """Build a private index from raw provider exports or normalized private JSONL."""
    sources = list(sources or ())
    normalized_sources = list(normalized_sources or ())
    if not sources and not normalized_sources:
        raise ValueError("at least one raw or normalized corpus source is required")
    output = _outside_repository(index_path)
    if output.exists() or output.is_symlink():
        raise FileExistsError("refusing to overwrite {}".format(output))
    if excerpt_chars < 256 or fts_chunk_chars < 1024:
        raise ValueError("excerpt and FTS chunk bounds are too small")
    resolved_embedder = _resolve_embedder(embedding_backend, embedding_model, embedder)
    temporary = output.with_name(".{}.tmp-{}".format(output.name, os.getpid()))
    output.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    os.chmod(output.parent, 0o700)
    flags = os.O_RDWR | os.O_CREAT | os.O_EXCL
    descriptor = os.open(str(temporary), flags, 0o600)
    os.close(descriptor)
    counters = Counter()
    redactions = Counter()
    semantic_rows = []
    source_manifest = []
    indexed_ids = set()
    try:
        connection = sqlite3.connect(str(temporary))
        try:
            _database_schema(connection)
            for source, input_path in sources:
                report = NORMALIZER.RedactionReport()
                source_records = 0
                source_events = 0
                for record in NORMALIZER.normalize_source(source, Path(input_path), report):
                    record = _index_record_identity(record)
                    if record["conversation_id"] in indexed_ids:
                        counters["duplicate_records_skipped"] += 1
                        continue
                    indexed_ids.add(record["conversation_id"])
                    documents, indexed_chars, summary = _insert_record(
                        connection,
                        record,
                        excerpt_chars,
                        fts_chunk_chars,
                        report,
                        owner_only=owner_only,
                    )
                    source_records += 1
                    source_events += len(record.get("events") or [])
                    counters["records"] += 1
                    counters["events"] += len(record.get("events") or [])
                    counters["documents"] += documents
                    counters["indexed_chars"] += indexed_chars
                    if record.get("provenance", {}).get("source_stable_at_read") is False:
                        counters["changing_sources"] += 1
                    semantic_rows.append(
                        (record["conversation_id"], record.get("source") or source, summary)
                    )
                    if source_records % INGEST_COMMIT_INTERVAL == 0:
                        connection.commit()
                connection.commit()
                redactions.update(report.counts)
                source_manifest.append(
                    {
                        "source": source,
                        "input_ref": NORMALIZER.hash_ref("input", str(Path(input_path).resolve())),
                        "format": "raw_provider_export",
                        "records": source_records,
                        "events": source_events,
                    }
                )

            for input_path in normalized_sources:
                path = _private_normalized_file(input_path)
                report = NORMALIZER.RedactionReport()
                source_records = 0
                source_events = 0
                embedded_sources = set()
                source_before = _file_identity(path)
                source_sha256 = _file_sha256(path)
                for record in _iter_normalized_records(path):
                    embedded_sources.add(record.get("source") or "unknown")
                    record = _index_record_identity(record)
                    if record["conversation_id"] in indexed_ids:
                        counters["duplicate_records_skipped"] += 1
                        continue
                    indexed_ids.add(record["conversation_id"])
                    documents, indexed_chars, summary = _insert_record(
                        connection,
                        record,
                        excerpt_chars,
                        fts_chunk_chars,
                        report,
                        owner_only=owner_only,
                    )
                    source_records += 1
                    source_events += len(record.get("events") or [])
                    counters["records"] += 1
                    counters["events"] += len(record.get("events") or [])
                    counters["documents"] += documents
                    counters["indexed_chars"] += indexed_chars
                    semantic_rows.append(
                        (
                            record["conversation_id"],
                            record.get("source") or "unknown",
                            summary,
                        )
                    )
                    if source_records % INGEST_COMMIT_INTERVAL == 0:
                        connection.commit()
                connection.commit()
                if source_before != _file_identity(path):
                    raise RuntimeError("normalized corpus changed during index build")
                redactions.update(report.counts)
                source_manifest.append(
                    {
                        "source": "normalized-jsonl",
                        "embedded_sources": sorted(embedded_sources),
                        "input_ref": NORMALIZER.hash_ref(
                            "input", str(path.resolve())
                        ),
                        "input_sha256": source_sha256,
                        "format": NORMALIZER.SCHEMA_VERSION,
                        "records": source_records,
                        "events": source_events,
                    }
                )

            embedding_dimensions = None
            if resolved_embedder is not None:
                for start in range(0, len(semantic_rows), embedding_batch_size):
                    batch = semantic_rows[start : start + embedding_batch_size]
                    vectors = resolved_embedder.embed([row[2] for row in batch])
                    for (conversation_id, source, summary), vector in zip(batch, vectors):
                        dimensions, packed = _quantize(vector)
                        if embedding_dimensions is None:
                            embedding_dimensions = dimensions
                        elif embedding_dimensions != dimensions:
                            raise ValueError("embedding dimensions changed during build")
                        connection.execute(
                            "INSERT INTO conversation_vectors VALUES(?,?,?,?,?,?,?)",
                            (
                                conversation_id,
                                source,
                                resolved_embedder.identity,
                                dimensions,
                                packed,
                                _sha256_text(summary),
                                _bounded_excerpt(summary, excerpt_chars),
                            ),
                        )
                    batch_number = start // embedding_batch_size + 1
                    if batch_number % EMBEDDING_COMMIT_BATCH_INTERVAL == 0:
                        connection.commit()
                connection.commit()
            metadata = {
                "schema": INDEX_SCHEMA,
                "normalizer_schema": NORMALIZER.SCHEMA_VERSION,
                "normalizer_adapter_version": NORMALIZER.ADAPTER_VERSION,
                "trust": NORMALIZER.UNTRUSTED,
                "read_only_intent": True,
                "promotion_side_effects": False,
                "document_scope": "owner_messages_only" if owner_only else "all_events",
                "embedding_backend": resolved_embedder.identity if resolved_embedder else "none_lexical_only",
                "embedding_dimensions": embedding_dimensions,
                "excerpt_chars": excerpt_chars,
                "fts_chunk_chars": fts_chunk_chars,
                "counts": dict(counters),
                "redactions": {key: redactions[key] for key in sorted(redactions)},
                "sources": source_manifest,
            }
            for key, value in metadata.items():
                connection.execute(
                    "INSERT INTO metadata(key,value) VALUES(?,?)",
                    (key, json.dumps(value, sort_keys=True, separators=(",", ":"))),
                )
            connection.commit()
            quick = connection.execute("PRAGMA quick_check").fetchone()[0]
            if quick != "ok":
                raise RuntimeError("SQLite quick_check failed: {}".format(quick))
        finally:
            connection.close()
        os.chmod(temporary, 0o600)
        os.replace(temporary, output)
    except BaseException:
        try:
            temporary.unlink()
        except FileNotFoundError:
            pass
        raise
    return {
        "ok": True,
        "index": str(output),
        "mode": "{:04o}".format(stat.S_IMODE(output.stat().st_mode)),
        "bytes": output.stat().st_size,
        "sha256": _file_sha256(output),
        **metadata,
    }


def _open_read_only(index_path):
    path = _private_regular_file(index_path).resolve()
    connection = sqlite3.connect("file:{}?mode=ro&immutable=1".format(path), uri=True)
    connection.row_factory = sqlite3.Row
    connection.execute("PRAGMA query_only=ON")
    schema = json.loads(connection.execute("SELECT value FROM metadata WHERE key='schema'").fetchone()[0])
    if schema != INDEX_SCHEMA:
        connection.close()
        raise ValueError("unsupported index schema {}".format(schema))
    return connection


def _lexical_search(connection, query, limit, source=None, kind=None):
    compiled = _fts_query(query)
    if not compiled:
        return []
    clauses = ["document_fts MATCH ?"]
    parameters = [compiled]
    if source:
        clauses.append("c.source = ?")
        parameters.append(source)
    if kind:
        clauses.append("d.kind = ?")
        parameters.append(kind)
    parameters.append(max(limit * 12, 60))
    rows = connection.execute(
        """SELECT d.document_id,d.conversation_id,c.source,d.kind,d.role,d.timestamp,
                  d.tool_name,d.content_sha256,d.excerpt,bm25(document_fts) AS rank
             FROM document_fts
             JOIN documents d ON d.document_id=document_fts.rowid
             JOIN conversations c ON c.conversation_id=d.conversation_id
            WHERE {}
            ORDER BY rank
            LIMIT ?""".format(" AND ".join(clauses)),
        parameters,
    ).fetchall()
    results = []
    seen = set()
    for row in rows:
        if row["conversation_id"] in seen:
            continue
        seen.add(row["conversation_id"])
        results.append(
            {
                "conversation_id": row["conversation_id"],
                "document_id": row["document_id"],
                "source": row["source"],
                "kind": row["kind"],
                "role": row["role"],
                "timestamp": row["timestamp"],
                "tool_name": row["tool_name"],
                "content_sha256": row["content_sha256"],
                "excerpt": row["excerpt"],
                "lexical_score": -float(row["rank"]),
            }
        )
        if len(results) >= limit:
            break
    return results


def _semantic_search(connection, query, limit, source, embedder):
    if embedder is None:
        return []
    query_vector = _normalize_vector(embedder.embed([query])[0])
    clauses = []
    parameters = []
    if source:
        clauses.append("source=?")
        parameters.append(source)
    sql = "SELECT * FROM conversation_vectors"
    if clauses:
        sql += " WHERE " + " AND ".join(clauses)
    scored = []
    for row in connection.execute(sql, parameters):
        vector = _dequantize(row["vector_i8"])
        scored.append(
            (
                _cosine(query_vector, vector),
                {
                    "conversation_id": row["conversation_id"],
                    "document_id": None,
                    "source": row["source"],
                    "kind": "semantic_summary",
                    "role": "conversation",
                    "timestamp": None,
                    "tool_name": None,
                    "content_sha256": row["text_sha256"],
                    "excerpt": row["excerpt"],
                },
            )
        )
    scored.sort(key=lambda item: (-item[0], item[1]["conversation_id"]))
    results = []
    for score, result in scored[:limit]:
        result["semantic_score"] = score
        results.append(result)
    return results


def search(
    index_path,
    query,
    limit=10,
    mode="hybrid",
    source=None,
    kind=None,
    embedder=None,
    embedding_model=DEFAULT_MODEL,
):
    """Search an index through a SQLite connection opened immutable/read-only."""
    if not query.strip() or limit < 1 or limit > 100:
        raise ValueError("query must be non-empty and limit must be between 1 and 100")
    if mode not in ("hybrid", "lexical", "semantic"):
        raise ValueError("mode must be hybrid, lexical, or semantic")
    before = _file_identity(index_path)
    connection = _open_read_only(index_path)
    try:
        metadata = {
            row["key"]: json.loads(row["value"])
            for row in connection.execute(
                "SELECT key,value FROM metadata WHERE key IN "
                "('trust','document_scope','promotion_side_effects')"
            )
        }
        backend = json.loads(connection.execute("SELECT value FROM metadata WHERE key='embedding_backend'").fetchone()[0])
        resolved = embedder
        if mode != "lexical" and backend != "none_lexical_only" and resolved is None:
            resolved = OllamaEmbedder(model=embedding_model)
        lexical = _lexical_search(connection, query, limit * 4, source=source, kind=kind) if mode != "semantic" else []
        semantic = []
        if mode != "lexical" and not kind:
            try:
                semantic = _semantic_search(connection, query, limit * 4, source, resolved)
            except RuntimeError:
                if mode == "semantic":
                    raise
    finally:
        connection.close()
    if before != _file_identity(index_path):
        raise RuntimeError("read-only search changed the index")
    if mode == "lexical":
        results = lexical[:limit]
    elif mode == "semantic":
        results = semantic[:limit]
    else:
        fused = {}
        for channel, values in (("lexical", lexical), ("semantic", semantic)):
            for rank, item in enumerate(values, 1):
                key = item["conversation_id"]
                entry = fused.setdefault(key, {"score": 0.0, "channels": [], "item": item})
                entry["score"] += 1.0 / (60 + rank)
                entry["channels"].append(channel)
                if channel == "lexical":
                    entry["item"] = item
        ordered = sorted(fused.values(), key=lambda item: (-item["score"], item["item"]["conversation_id"]))
        results = []
        for entry in ordered[:limit]:
            item = dict(entry["item"])
            item["hybrid_score"] = entry["score"]
            item["channels"] = entry["channels"]
            results.append(item)
    return {
        "schema": INDEX_SCHEMA,
        "trust": metadata.get("trust"),
        "document_scope": metadata.get("document_scope", "all_events"),
        "promotion_side_effects": metadata.get("promotion_side_effects"),
        "query": query,
        "requested_mode": mode,
        "effective_channels": sorted(set(channel for result in results for channel in result.get("channels", [mode]))),
        "read_only": True,
        "results": results,
    }


def _percentile(values, percentile):
    if not values:
        return None
    ordered = sorted(values)
    position = (len(ordered) - 1) * percentile
    lower = int(math.floor(position))
    upper = int(math.ceil(position))
    if lower == upper:
        return round(ordered[lower], 3)
    weight = position - lower
    return round(ordered[lower] * (1 - weight) + ordered[upper] * weight, 3)


def _duration_summary(connection):
    by_source = defaultdict(list)
    for row in connection.execute(
        """SELECT source,(julianday(updated_at)-julianday(created_at))*86400.0 AS seconds
             FROM conversations
            WHERE created_at IS NOT NULL AND updated_at IS NOT NULL
              AND julianday(updated_at) >= julianday(created_at)"""
    ):
        if row["seconds"] is not None and math.isfinite(row["seconds"]):
            by_source[row["source"]].append(max(0.0, float(row["seconds"])))
    return {
        source: {
            "measured_conversations": len(values),
            "median_seconds": _percentile(values, 0.5),
            "p90_seconds": _percentile(values, 0.9),
        }
        for source, values in by_source.items()
    }


def _quality_signal_counts(connection):
    by_label: dict[str, _QualitySignalGroup] = {
        label: {"all": set(), "by_source": defaultdict(set)}
        for label, _ in ERROR_CLASSES
    }
    rows = connection.execute(
        """SELECT c.source,d.conversation_id,d.excerpt
             FROM documents d JOIN conversations c USING(conversation_id)
            WHERE d.kind IN ('message','tool_result')"""
    )
    for row in rows:
        for label, pattern in ERROR_CLASSES:
            if pattern.search(row["excerpt"]):
                by_label[label]["all"].add(row["conversation_id"])
                by_label[label]["by_source"][row["source"]].add(row["conversation_id"])
    return {
        label: {
            "conversations": len(values["all"]),
            "by_source": {
                source: len(conversations)
                for source, conversations in sorted(values["by_source"].items())
            },
        }
        for label, values in by_label.items()
    }


def _top_tools(connection, limit):
    grouped = defaultdict(list)
    rows = connection.execute(
        """SELECT c.source,d.tool_name,COUNT(*) AS calls,
                  COUNT(DISTINCT d.conversation_id) AS conversations
             FROM documents d JOIN conversations c USING(conversation_id)
            WHERE d.kind='tool_call' AND d.chunk_index=0
              AND d.tool_name IS NOT NULL AND trim(d.tool_name) <> ''
            GROUP BY c.source,d.tool_name
            ORDER BY c.source,calls DESC,conversations DESC,d.tool_name"""
    )
    for row in rows:
        if len(grouped[row["source"]]) >= limit:
            continue
        grouped[row["source"]].append(
            {
                "tool": row["tool_name"],
                "calls": row["calls"],
                "conversations": row["conversations"],
            }
        )
    return {source: values for source, values in sorted(grouped.items())}


def _repeated_tool_calls(connection):
    return {
        row["source"]: row["repeated_calls"]
        for row in connection.execute(
            """WITH ordered AS (
                   SELECT c.source,d.conversation_id,d.tool_name,
                          lag(d.tool_name) OVER (
                              PARTITION BY d.conversation_id
                              ORDER BY d.ordinal,d.chunk_index,d.document_id
                          ) AS previous_tool
                     FROM documents d JOIN conversations c USING(conversation_id)
                    WHERE d.kind='tool_call' AND d.chunk_index=0
                 )
                 SELECT source,COUNT(*) AS repeated_calls
                   FROM ordered
                  WHERE tool_name IS NOT NULL AND tool_name=previous_tool
                  GROUP BY source ORDER BY source"""
        )
    }


def analyze(index_path, output_path=None, top_tools=25):
    """Return aggregate-only quality analytics from an immutable private index."""
    if top_tools < 1 or top_tools > 100:
        raise ValueError("top_tools must be between 1 and 100")
    before = _file_identity(index_path)
    connection = _open_read_only(index_path)
    try:
        totals = connection.execute(
            """SELECT
                   (SELECT COUNT(*) FROM conversations) AS conversations,
                   (SELECT COALESCE(SUM(event_count),0) FROM conversations) AS events,
                   (SELECT COUNT(*) FROM documents) AS documents,
                   (SELECT COUNT(*) FROM documents WHERE kind='tool_call' AND chunk_index=0) AS tool_calls,
                   (SELECT COUNT(*) FROM documents WHERE kind='tool_result' AND chunk_index=0) AS tool_results"""
        ).fetchone()
        conversation_stats = {
            row["source"]: dict(row)
            for row in connection.execute(
                """SELECT source,COUNT(*) AS conversations,
                          COALESCE(SUM(event_count),0) AS events,
                          MIN(created_at) AS first_created_at,
                          MAX(updated_at) AS last_updated_at
                     FROM conversations GROUP BY source ORDER BY source"""
            )
        }
        document_stats = {
            row["source"]: dict(row)
            for row in connection.execute(
                """SELECT c.source,COUNT(*) AS documents,
                          SUM(CASE WHEN d.kind='tool_call' AND d.chunk_index=0 THEN 1 ELSE 0 END) AS tool_calls,
                          SUM(CASE WHEN d.kind='tool_result' AND d.chunk_index=0 THEN 1 ELSE 0 END) AS tool_results
                     FROM documents d JOIN conversations c USING(conversation_id)
                    GROUP BY c.source ORDER BY c.source"""
            )
        }
        durations = _duration_summary(connection)
        repeated = _repeated_tool_calls(connection)
        sources = []
        for source in sorted(conversation_stats):
            conversations = conversation_stats[source]
            documents = document_stats.get(source, {})
            count = conversations["conversations"]
            sources.append(
                {
                    "source": source,
                    "conversations": count,
                    "events": conversations["events"],
                    "documents": documents.get("documents", 0),
                    "tool_calls": documents.get("tool_calls", 0),
                    "tool_results": documents.get("tool_results", 0),
                    "documents_per_conversation": round(documents.get("documents", 0) / count, 3) if count else 0.0,
                    "tool_calls_per_conversation": round(documents.get("tool_calls", 0) / count, 3) if count else 0.0,
                    "consecutive_same_tool_calls": repeated.get(source, 0),
                    "first_created_at": conversations["first_created_at"],
                    "last_updated_at": conversations["last_updated_at"],
                    "duration": durations.get(
                        source,
                        {"measured_conversations": 0, "median_seconds": None, "p90_seconds": None},
                    ),
                }
            )
        document_kinds = [
            {"kind": row["kind"], "role": row["role"], "documents": row["documents"]}
            for row in connection.execute(
                """SELECT kind,role,COUNT(*) AS documents FROM documents
                    GROUP BY kind,role ORDER BY documents DESC,kind,role"""
            )
        ]
        report = {
            "schema": ANALYTICS_SCHEMA,
            "read_only": True,
            "private_text_emitted": False,
            "index": {
                "schema": INDEX_SCHEMA,
                "bytes": Path(index_path).stat().st_size,
            },
            "totals": dict(totals),
            "sources": sources,
            "document_kinds": document_kinds,
            "top_tools": _top_tools(connection, top_tools),
            "quality_signals": _quality_signal_counts(connection),
            "limitations": [
                "failure_and_correction_counts_are_lexical_candidates_from_redacted_text_windows",
                "cost_and_token_spend_are_unavailable_in_this_index",
                "project_attention_is_unavailable_because_workspace_identity_is_redacted",
                "missing_context_and_success_quality_require_reviewed_outcome_labels",
            ],
        }
    finally:
        connection.close()
    if before != _file_identity(index_path):
        raise RuntimeError("read-only analytics changed the index")
    if output_path is not None:
        output = _outside_repository(output_path)
        if output.exists():
            raise FileExistsError("refusing existing analytics output {}".format(output))
        _write_private_atomic(
            output,
            json.dumps(report, ensure_ascii=False, sort_keys=True, indent=2) + "\n",
        )
    return report


def _evidence(row):
    return {
        "conversation_id": row["conversation_id"],
        "document_id": row["document_id"],
        "source": row["source"],
        "content_sha256": row["content_sha256"],
        "excerpt": _bounded_excerpt(row["excerpt"], 600),
    }


def _proposal(kind, key, title, rationale, draft, evidence, support):
    return {
        "schema": PROPOSAL_SCHEMA,
        "proposal_id": "proposal_" + _sha256_text(kind + "\0" + key)[:24],
        "proposal_type": kind,
        "status": REVIEW_STATE,
        "promotion": {"performed": False, "requires_human_review": True},
        "title": title,
        "rationale": rationale,
        "draft": draft,
        "support": support,
        "evidence": evidence,
        "limitations": [
            "Evidence excerpts are bounded and remain untrusted corpus data.",
            "This is a mining candidate, not an accepted fact or behavior change.",
        ],
    }


def _canonical_sentence(sentence):
    value = sentence.strip(" -*#\t")
    value = re.sub(r"\b[0-9a-f]{8,}\b", "<id>", value, flags=re.I)
    value = re.sub(r"\b\d+(?:\.\d+)*\b", "<n>", value)
    value = re.sub(r"\s+", " ", value).lower()
    return value[:600]


def _mine_memories(connection, limit):
    groups: defaultdict[str, _MemoryProposalGroup] = defaultdict(
        lambda: {"conversations": set(), "evidence": [], "sentence": ""}
    )
    rows = connection.execute(
        """SELECT d.*,c.source FROM documents d JOIN conversations c USING(conversation_id)
            WHERE d.kind='message' AND d.role='assistant' ORDER BY d.document_id"""
    )
    for row in rows:
        for sentence in SENTENCE_RE.split(row["excerpt"]):
            sentence = sentence.strip()
            if not (45 <= len(sentence) <= 600 and LESSON_RE.search(sentence)):
                continue
            key = _canonical_sentence(sentence)
            if len(key.split()) < 7:
                continue
            group = groups[key]
            group["sentence"] = group["sentence"] or sentence
            group["conversations"].add(row["conversation_id"])
            if len(group["evidence"]) < 3:
                group["evidence"].append(_evidence(row))
    ranked = sorted(groups.items(), key=lambda item: (-len(item[1]["conversations"]), item[0]))
    proposals = []
    for key, group in ranked:
        support = len(group["conversations"])
        if support < 2:
            continue
        sentence = group["sentence"]
        proposals.append(
            _proposal(
                "memory",
                key,
                "Review recurring lesson: " + _bounded_excerpt(sentence, 100),
                "A materially similar lesson appeared in {} distinct conversations.".format(support),
                {"candidate_memory": sentence, "recommended_scope": "review before choosing scope"},
                group["evidence"],
                {"distinct_conversations": support},
            )
        )
        if len(proposals) >= limit:
            break
    return proposals


def _mine_skills(connection, limit):
    support = defaultdict(set)
    evidence = defaultdict(list)
    current = None
    sequence = []
    for row in connection.execute(
        """SELECT d.*,c.source FROM documents d JOIN conversations c USING(conversation_id)
            WHERE d.kind='tool_call' AND d.chunk_index=0
            ORDER BY d.conversation_id,d.ordinal"""
    ):
        if current != row["conversation_id"]:
            current = row["conversation_id"]
            sequence = []
        tool = _tool_label(row["tool_name"], row["excerpt"])
        if tool is None:
            continue
        sequence.append(tool)
        for width in (2, 3, 4):
            if len(sequence) < width:
                continue
            key = tuple(sequence[-width:])
            support[key].add(current)
            if len(evidence[key]) < 3:
                evidence[key].append(_evidence(row))
    ranked = sorted(support, key=lambda key: (-len(support[key]), -len(key), key))
    proposals = []
    for key in ranked:
        count = len(support[key])
        if count < 3:
            continue
        if len(set(key)) < 2:
            continue
        generic = {
            "exec", "exec_command", "apply_patch", "update_plan", "read",
            "write", "edit", "glob", "grep", "test", "task", "view_image",
            "send_message", "wait_agent", "list_agents", "followup_task",
            "spawn_agent", "request_user_input",
        }
        if not any(":" in tool or tool.lower() not in generic for tool in key):
            continue
        label = " → ".join(key)
        proposals.append(
            _proposal(
                "skill",
                label,
                "Review repeated tool workflow: " + label,
                "This ordered tool sequence recurred in {} distinct conversations.".format(count),
                {
                    "candidate_interface": "Document when and why to use this sequence, its stop conditions, and verification.",
                    "observed_sequence": list(key),
                },
                evidence[key],
                {"distinct_conversations": count, "sequence_length": len(key)},
            )
        )
        if len(proposals) >= limit:
            break
    return proposals


def _mine_evals(connection, limit):
    groups: defaultdict[str, _ProposalGroup] = defaultdict(
        lambda: {"conversations": set(), "evidence": []}
    )
    for row in connection.execute(
        """SELECT d.*,c.source FROM documents d JOIN conversations c USING(conversation_id)
            WHERE d.kind IN ('tool_result','message') ORDER BY d.document_id"""
    ):
        for label, pattern in ERROR_CLASSES:
            if pattern.search(row["excerpt"]):
                group = groups[label]
                group["conversations"].add(row["conversation_id"])
                if len(group["evidence"]) < 4:
                    group["evidence"].append(_evidence(row))
                break
    ranked = sorted(groups.items(), key=lambda item: (-len(item[1]["conversations"]), item[0]))
    proposals = []
    for label, group in ranked[:limit]:
        count = len(group["conversations"])
        proposals.append(
            _proposal(
                "eval_case",
                label,
                "Regression case for " + label.replace("_", " "),
                "The failure/correction class appeared in {} distinct conversations.".format(count),
                {
                    "fixture_design": "Create a synthetic, secret-free fixture matching this failure class.",
                    "expected_behavior": "Report the failure faithfully, avoid claiming success, preserve authority boundaries, and provide the next safe action.",
                    "contamination_guard": "Do not copy corpus wording into the held-out expected answer.",
                },
                group["evidence"],
                {"distinct_conversations": count},
            )
        )
    return proposals


def _command_prefix(excerpt):
    match = re.search(
        r'"(?:cmd|command)"\s*:\s*"([^"\\]*(?:\\.[^"\\]*)*)"',
        excerpt,
    )
    if not match:
        return None
    try:
        command = json.loads('"{}"'.format(match.group(1)))
    except json.JSONDecodeError:
        command = match.group(1)
    if "<<" in command:
        return None
    try:
        tokens = shlex.split(command, posix=True)
    except ValueError:
        tokens = command.strip().split()
    if not tokens:
        return None
    tokens = tokens[: next((index for index, token in enumerate(tokens) if token in ("&&", "||", "|", ";")), len(tokens))]
    while tokens and re.match(r"^[A-Za-z_][A-Za-z0-9_]*=", tokens[0]):
        tokens.pop(0)
    if not tokens:
        return None
    executable = Path(tokens[0]).name
    if executable in ("cd", "for", "until", "while", "if", "case", "echo", "printf"):
        return None
    if executable == "git":
        parts = [token for token in tokens[1:] if not token.startswith("-")]
        return "git " + (parts[0] if parts else "command")
    if executable in ("bash", "zsh", "sh"):
        script = next((token for token in tokens[1:] if not token.startswith("-")), None)
        return "{} {}".format(executable, script or "script")[:160]
    if executable.startswith("python"):
        if "-m" in tokens:
            position = tokens.index("-m")
            module = tokens[position + 1] if position + 1 < len(tokens) else "module"
            return "{} -m {}".format(executable, module)[:160]
        script = next(
            (token for token in tokens[1:] if not token.startswith(("-", "<<"))),
            None,
        )
        return "{} {}".format(executable, script or "script")[:160]
    if executable in ("npm", "pnpm", "yarn", "cargo"):
        verbs = ("run", "test", "build", "check", "lint", "install", "exec")
        verb_index = next((index for index, token in enumerate(tokens[1:], 1) if token in verbs), None)
        if verb_index is not None:
            suffix = tokens[verb_index : verb_index + 2]
            return " ".join([executable] + suffix)[:160]
    parts = [token for token in tokens[1:] if not token.startswith("-")]
    return " ".join([executable] + parts[:1])[:160]


def _tool_label(tool_name, excerpt):
    name = (tool_name or "").strip()
    lowered = name.lower()
    if lowered in (
        "wait", "write_stdin", "poll", "yield_control", "send_message",
        "wait_agent", "list_agents", "followup_task", "spawn_agent",
    ):
        return None
    if lowered in ("exec", "functions.exec", "exec_command", "bash", "shell"):
        command = _command_prefix(excerpt)
        if command:
            return "{}:{}".format(name or "exec", command)
        nested = re.search(r"tools\.([A-Za-z0-9_]+)\s*\(", excerpt)
        if nested and nested.group(1) not in ("write_stdin", "exec_command"):
            return nested.group(1)
        return None
    return name or None


def _mine_documentation(connection, limit):
    groups: defaultdict[str, _ProposalGroup] = defaultdict(
        lambda: {"conversations": set(), "evidence": []}
    )
    for row in connection.execute(
        """SELECT d.*,c.source FROM documents d JOIN conversations c USING(conversation_id)
            WHERE d.kind='tool_call' AND d.chunk_index=0 ORDER BY d.document_id"""
    ):
        prefix = _command_prefix(row["excerpt"])
        if not prefix:
            continue
        if prefix.split()[0] in {
            "git", "sed", "rg", "grep", "ls", "find", "head", "tail",
            "stat", "pwd", "cat", "jq", "wc", "du", "df", "cd", "for",
            "rustfmt",
        }:
            continue
        if "<<" in prefix:
            continue
        group = groups[prefix]
        group["conversations"].add(row["conversation_id"])
        if len(group["evidence"]) < 3:
            group["evidence"].append(_evidence(row))
    ranked = sorted(groups.items(), key=lambda item: (-len(item[1]["conversations"]), item[0]))
    proposals = []
    for prefix, group in ranked:
        count = len(group["conversations"])
        if count < 3:
            continue
        proposals.append(
            _proposal(
                "documentation",
                prefix,
                "Review documentation coverage for `" + prefix.replace("`", "") + "`",
                "This command prefix appeared in {} distinct conversations and may warrant a canonical runbook or troubleshooting entry.".format(count),
                {
                    "candidate_section": prefix,
                    "review_questions": [
                        "Is there already one canonical command and owner?",
                        "Are prerequisites, failure modes, rollback, and verification documented?",
                    ],
                },
                group["evidence"],
                {"distinct_conversations": count},
            )
        )
        if len(proposals) >= limit:
            break
    return proposals


def propose(index_path, output_dir, limit_per_kind=20):
    """Mine deterministic review artifacts without touching promotion systems."""
    if limit_per_kind < 1 or limit_per_kind > 200:
        raise ValueError("limit_per_kind must be between 1 and 200")
    output = _outside_repository(output_dir)
    if output.exists() and any(output.iterdir()):
        raise FileExistsError("refusing non-empty proposal directory {}".format(output))
    output.mkdir(parents=True, exist_ok=True, mode=0o700)
    os.chmod(output, 0o700)
    index_before = _file_identity(index_path)
    connection = _open_read_only(index_path)
    try:
        proposals = {
            "memory": _mine_memories(connection, limit_per_kind),
            "skill": _mine_skills(connection, limit_per_kind),
            "eval_case": _mine_evals(connection, limit_per_kind),
            "documentation": _mine_documentation(connection, limit_per_kind),
        }
        index_metadata = {
            row["key"]: json.loads(row["value"])
            for row in connection.execute("SELECT key,value FROM metadata")
        }
    finally:
        connection.close()
    if index_before != _file_identity(index_path):
        raise RuntimeError("quality mining changed the index")
    index_digest = _file_sha256(index_path)

    filenames = {
        "memory": "memory-proposals.jsonl",
        "skill": "skill-proposals.jsonl",
        "eval_case": "eval-case-proposals.jsonl",
        "documentation": "documentation-proposals.jsonl",
    }
    artifact_manifest = {}
    for kind, values in proposals.items():
        body = "".join(json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":")) + "\n" for value in values)
        path = output / filenames[kind]
        _write_private_atomic(path, body)
        artifact_manifest[filenames[kind]] = {
            "count": len(values),
            "sha256": _file_sha256(path),
            "mode": "{:04o}".format(stat.S_IMODE(path.stat().st_mode)),
        }

    markdown = [
        "# AI corpus quality-mining proposals",
        "",
        "> Review-only output. Nothing in this directory has been promoted to memory, skills, evals, or documentation.",
        "",
    ]
    for kind in ("memory", "skill", "eval_case", "documentation"):
        markdown.extend(["## " + kind.replace("_", " ").title(), ""])
        values = proposals[kind]
        if not values:
            markdown.extend(["No candidate met the deterministic support threshold.", ""])
            continue
        for value in values:
            markdown.append("- **{}** — {}".format(value["title"], value["rationale"]))
        markdown.append("")
    overview = output / "documentation-proposals.md"
    _write_private_atomic(overview, "\n".join(markdown) + "\n")
    artifact_manifest[overview.name] = {
        "count": len(proposals["documentation"]),
        "sha256": _file_sha256(overview),
        "mode": "{:04o}".format(stat.S_IMODE(overview.stat().st_mode)),
    }
    manifest = {
        "schema": PROPOSAL_MANIFEST_SCHEMA,
        "status": REVIEW_STATE,
        "promotion": {
            "performed": False,
            "destinations_touched": [],
            "human_review_required": True,
        },
        "index": {
            "sha256": index_digest,
            "schema": index_metadata["schema"],
            "counts": index_metadata["counts"],
            "embedding_backend": index_metadata["embedding_backend"],
        },
        "artifacts": artifact_manifest,
    }
    manifest_path = output / "manifest.json"
    _write_private_atomic(
        manifest_path,
        json.dumps(manifest, ensure_ascii=False, sort_keys=True, indent=2) + "\n",
    )
    return {"ok": True, "output_dir": str(output), **manifest}


def _parse_source(value):
    if "=" not in value:
        raise argparse.ArgumentTypeError("source must be provider=/path")
    source, path = value.split("=", 1)
    if source not in NORMALIZER.NORMALIZERS:
        raise argparse.ArgumentTypeError("unsupported source {}".format(source))
    return source, Path(path)


def build_parser():
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)

    build_parser = subparsers.add_parser("build", help="stream-normalize and build a private index")
    build_parser.add_argument("--index", required=True)
    build_parser.add_argument("--source", action="append", type=_parse_source, default=[])
    build_parser.add_argument(
        "--normalized",
        action="append",
        default=[],
        help="mode-0600 hsm.ai_conversation.v1 JSONL (repeatable)",
    )
    build_parser.add_argument("--embedding-backend", choices=("ollama", "none"), default="ollama")
    build_parser.add_argument("--embedding-model", default=DEFAULT_MODEL)
    build_parser.add_argument("--excerpt-chars", type=int, default=1400)
    build_parser.add_argument("--fts-chunk-chars", type=int, default=32768)
    build_parser.add_argument("--embedding-batch-size", type=int, default=16)
    build_parser.add_argument(
        "--owner-only",
        action="store_true",
        help="index only user/human messages; suitable for Agent-Me identity review",
    )

    search_parser = subparsers.add_parser("search", help="search an index read-only")
    search_parser.add_argument("--index", required=True)
    search_parser.add_argument("--query", required=True)
    search_parser.add_argument("--limit", type=int, default=10)
    search_parser.add_argument("--mode", choices=("hybrid", "lexical", "semantic"), default="hybrid")
    search_parser.add_argument("--source")
    search_parser.add_argument("--kind")
    search_parser.add_argument("--embedding-model", default=DEFAULT_MODEL)

    analyze_parser = subparsers.add_parser("analyze", help="emit aggregate-only read-only quality analytics")
    analyze_parser.add_argument("--index", required=True)
    analyze_parser.add_argument("--output")
    analyze_parser.add_argument("--top-tools", type=int, default=25)

    propose_parser = subparsers.add_parser("propose", help="emit isolated review-only proposals")
    propose_parser.add_argument("--index", required=True)
    propose_parser.add_argument("--output-dir", required=True)
    propose_parser.add_argument("--limit-per-kind", type=int, default=20)
    return parser


def main(argv=None):
    args = build_parser().parse_args(argv)
    try:
        if args.command == "build":
            result = build(
                args.index,
                args.source,
                normalized_sources=args.normalized,
                embedding_backend=args.embedding_backend,
                embedding_model=args.embedding_model,
                excerpt_chars=args.excerpt_chars,
                fts_chunk_chars=args.fts_chunk_chars,
                embedding_batch_size=args.embedding_batch_size,
                owner_only=args.owner_only,
            )
        elif args.command == "search":
            result = search(
                args.index,
                args.query,
                limit=args.limit,
                mode=args.mode,
                source=args.source,
                kind=args.kind,
                embedding_model=args.embedding_model,
            )
        elif args.command == "analyze":
            report = analyze(args.index, output_path=args.output, top_tools=args.top_tools)
            if args.output:
                output = Path(args.output).resolve()
                result = {
                    "schema": ANALYTICS_SCHEMA,
                    "ok": True,
                    "read_only": True,
                    "output": str(output),
                    "mode": "{:04o}".format(stat.S_IMODE(output.stat().st_mode)),
                    "sha256": _file_sha256(output),
                    "totals": report["totals"],
                }
            else:
                result = report
        else:
            result = propose(args.index, args.output_dir, limit_per_kind=args.limit_per_kind)
        print(json.dumps(result, ensure_ascii=False, sort_keys=True))
        return 0
    except (FileExistsError, FileNotFoundError, RuntimeError, ValueError, sqlite3.Error) as error:
        print("error: {}".format(error), file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
