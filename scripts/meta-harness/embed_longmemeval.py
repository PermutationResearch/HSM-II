#!/usr/bin/env python3
"""Embed the pooled LongMemEval corpus with a local Ollama model.

Produces runs/longmemeval_embeddings.json for the Rust benchmark harness
(src/eval/longmemeval_bench.rs, bead hsm-memory-retrieval-benchmark-1lq).

Session pooling MUST mirror load_pooled_corpus exactly: first occurrence of a
session_id wins, text = "role: content" turns joined by newlines. Queries are
embedded from the raw question text. Real embeddings only — any Ollama failure
aborts the run rather than filling in zeros.
"""

import json
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
CORPUS = REPO / "external/LongMemEval/data/longmemeval_oracle.json"
OUT = REPO / "runs/longmemeval_embeddings.json"
MODEL = "qwen3-embedding:0.6b"
OLLAMA = "http://localhost:11434/api/embed"
BATCH = 4
# The 0.6b embedder's runner dies (400/EOF) on long inputs under memory
# pressure. Head-truncate to a length it embeds reliably; the cap is recorded
# in the artifact so the measurement's input policy is explicit. This measures
# semantic retrieval over session HEADS, stated as a limitation on the bead.
MAX_CHARS = 2000


def embed_batch(texts):
    body = json.dumps({"model": MODEL, "input": texts}).encode()
    request = urllib.request.Request(
        OLLAMA, data=body, headers={"Content-Type": "application/json"}
    )
    try:
        with urllib.request.urlopen(request, timeout=600) as response:
            payload = json.load(response)
    except urllib.error.HTTPError as error:
        detail = error.read().decode(errors="replace")[:300]
        raise RuntimeError(f"ollama {error.code}: {detail}") from error
    embeddings = payload.get("embeddings")
    if not embeddings or len(embeddings) != len(texts):
        raise RuntimeError(f"embedding count mismatch: {len(embeddings or [])} != {len(texts)}")
    return embeddings


def embed_one(text, key):
    """Embeds one item, retrying an EOF/transient runner crash once before
    giving up. Never zero-fills: a persistent failure aborts the run."""
    for attempt in range(3):
        try:
            return embed_batch([text])[0]
        except Exception as error:
            if attempt == 2:
                raise RuntimeError(f"item {key!r} (len {len(text)}) failed: {error}") from error
            time.sleep(1.0)


def main():
    questions = json.loads(CORPUS.read_text())
    sessions = {}
    queries = []
    for question in questions:
        for session_id, turns in zip(
            question["haystack_session_ids"], question["haystack_sessions"]
        ):
            if session_id not in sessions:
                sessions[session_id] = "\n".join(
                    f"{turn['role']}: {turn['content']}" for turn in turns
                )
        queries.append((question["question_id"], question["question"]))

    print(f"sessions={len(sessions)} queries={len(queries)} model={MODEL}")
    started = time.time()

    def embed_all(items):
        out = {}
        keys = [key for key, _ in items]
        texts = [text[:MAX_CHARS] for _, text in items]
        for offset in range(0, len(texts), BATCH):
            chunk = texts[offset : offset + BATCH]
            try:
                vectors = embed_batch(chunk)
            except Exception:
                # Isolate the failing item rather than losing the batch; a
                # single item that still fails aborts the run (no zero-fill)
                # after naming the offender.
                vectors = []
                for index, text in enumerate(chunk):
                    vectors.append(embed_one(text, keys[offset + index]))
            for key, vector in zip(keys[offset : offset + BATCH], vectors):
                out[key] = vector
            done = min(offset + BATCH, len(texts))
            if done % 160 == 0 or done == len(texts):
                print(f"  embedded {done}/{len(texts)} ({time.time() - started:.0f}s)")
        return out

    session_vectors = embed_all(sorted(sessions.items()))
    query_vectors = embed_all(queries)
    elapsed = time.time() - started

    OUT.parent.mkdir(exist_ok=True)
    OUT.write_text(
        json.dumps(
            {
                "model": MODEL,
                "max_chars": MAX_CHARS,
                "embed_wall_seconds": round(elapsed, 1),
                "dimensions": len(next(iter(session_vectors.values()))),
                "sessions": session_vectors,
                "queries": query_vectors,
            }
        )
    )
    print(f"wrote {OUT} in {elapsed:.0f}s")


if __name__ == "__main__":
    sys.exit(main())
