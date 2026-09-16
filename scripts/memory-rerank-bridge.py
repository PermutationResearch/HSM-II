#!/usr/bin/env python3
"""Bridge HSM company-memory rerank API → llama.cpp / LM Studio rerank endpoints.

HSM expects POST /rerank with:
  {"query": "...", "candidates": [{"id": "<uuid>", "text": "..."}, ...]}
and returns:
  {"scores": [{"id": "<uuid>", "score": 0.0..1.0}, ...]}

Upstream (set HSM_MEMORY_RERANK_LLAMACPP_URL):
  - llama.cpp: POST {base}/v1/rerank or /rerank with {"query", "documents": [str, ...]}
  - LM Studio may expose the same when a rerank model is loaded (Qwen3-Reranker-0.6B).

Run:
  python3 scripts/memory-rerank-bridge.py
  # default listen http://127.0.0.1:8765/rerank → upstream http://127.0.0.1:1234/v1/rerank
"""

from __future__ import annotations

import json
import os
import sys
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from typing import Any, List, Optional
from urllib.error import HTTPError, URLError
from urllib.request import Request, urlopen

LISTEN_HOST = os.environ.get("HSM_MEMORY_RERANK_BRIDGE_HOST", "127.0.0.1")
LISTEN_PORT = int(os.environ.get("HSM_MEMORY_RERANK_BRIDGE_PORT", "8765"))
UPSTREAM = os.environ.get(
    "HSM_MEMORY_RERANK_LLAMACPP_URL", "http://127.0.0.1:1234/v1/rerank"
).rstrip("/")
OLLAMA_BASE = os.environ.get(
    "HSM_OLLAMA_EMBED_URL", os.environ.get("OLLAMA_URL", "http://127.0.0.1:11434")
).rstrip("/")
if OLLAMA_BASE.endswith("/v1"):
    OLLAMA_BASE = OLLAMA_BASE[:-3]
OLLAMA_RERANK_MODEL = os.environ.get(
    "HSM_MEMORY_RERANK_OLLAMA_MODEL", "qwen3-embedding:0.6b"
)
RERANK_BACKEND = os.environ.get("HSM_MEMORY_RERANK_BACKEND", "llamacpp").strip().lower()
TIMEOUT_SECS = float(os.environ.get("HSM_MEMORY_RERANK_TIMEOUT_SECS", "25"))


def _post_json(url: str, body: dict[str, Any]) -> dict[str, Any]:
    data = json.dumps(body).encode("utf-8")
    req = Request(
        url,
        data=data,
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    with urlopen(req, timeout=TIMEOUT_SECS) as resp:
        raw = resp.read().decode("utf-8", errors="replace")
    return json.loads(raw) if raw.strip() else {}


def _cosine(a: List[float], b: List[float]) -> float:
    if not a or not b or len(a) != len(b):
        return 0.0
    dot = sum(x * y for x, y in zip(a, b))
    na = sum(x * x for x in a) ** 0.5
    nb = sum(y * y for y in b) ** 0.5
    if na <= 0.0 or nb <= 0.0:
        return 0.0
    return dot / (na * nb)


def ollama_embed(text: str) -> List[float]:
    url = f"{OLLAMA_BASE}/api/embeddings"
    payload = {"model": OLLAMA_RERANK_MODEL, "prompt": text}
    out = _post_json(url, payload)
    arr = out.get("embedding") or []
    return [float(x) for x in arr]


def ollama_embed_rerank(query: str, documents: List[str]) -> List[float]:
    """Rerank via cosine similarity of Ollama embeddings (Qwen3-Embedding-0.6B)."""
    q_emb = ollama_embed(query)
    scores: List[float] = []
    for doc in documents:
        d_emb = ollama_embed(doc)
        n = min(len(q_emb), len(d_emb))
        scores.append(_cosine(q_emb[:n], d_emb[:n]))
    return scores


def llamacpp_rerank(query: str, documents: list[str]) -> list[float]:
    """Call llama.cpp-style rerank; try a few path variants."""
    bases = [UPSTREAM]
    if UPSTREAM.endswith("/v1/rerank"):
        bases.append(UPSTREAM.replace("/v1/rerank", "/rerank"))
    elif UPSTREAM.endswith("/rerank"):
        bases.append(UPSTREAM.replace("/rerank", "/v1/rerank"))
    else:
        bases.extend([UPSTREAM + "/v1/rerank", UPSTREAM + "/rerank"])

    payload = {"query": query, "documents": documents}
    last_err: Optional[Exception] = None
    for url in dict.fromkeys(bases):
        try:
            out = _post_json(url, payload)
        except (HTTPError, URLError, json.JSONDecodeError, TimeoutError) as e:
            last_err = e
            continue
        scores = _parse_upstream_scores(out, len(documents))
        if scores is not None:
            return scores
    if last_err is not None:
        raise last_err
    return [0.0] * len(documents)


def _parse_upstream_scores(out: dict[str, Any], n: int) -> Optional[List[float]]:
    # OpenAI-style: results[].relevance_score + index
    if isinstance(out.get("results"), list):
        scores = [0.0] * n
        for row in out["results"]:
            if not isinstance(row, dict):
                continue
            idx = row.get("index", row.get("document", {}).get("index"))
            if idx is None:
                continue
            try:
                i = int(idx)
            except (TypeError, ValueError):
                continue
            if 0 <= i < n:
                scores[i] = float(row.get("relevance_score", row.get("score", 0.0)))
        return scores
    # llama.cpp alternate: data[].score
    if isinstance(out.get("data"), list):
        scores = [0.0] * n
        for row in out["data"]:
            if not isinstance(row, dict):
                continue
            idx = row.get("index")
            if idx is None:
                continue
            try:
                i = int(idx)
            except (TypeError, ValueError):
                continue
            if 0 <= i < n:
                scores[i] = float(row.get("score", row.get("relevance_score", 0.0)))
        return scores
    return None


class Handler(BaseHTTPRequestHandler):
    def log_message(self, format: str, *args: Any) -> None:
        sys.stderr.write(
            f"[memory-rerank-bridge] {self.address_string()} - {format % args}\n"
        )

    def do_POST(self) -> None:
        if self.path.rstrip("/") not in ("/rerank", ""):
            self.send_error(404)
            return
        length = int(self.headers.get("Content-Length", "0") or "0")
        raw = self.rfile.read(length).decode("utf-8", errors="replace")
        try:
            body = json.loads(raw) if raw.strip() else {}
        except json.JSONDecodeError:
            self.send_error(400, "invalid json")
            return
        query = str(body.get("query", ""))
        candidates = body.get("candidates") or []
        if not query or not isinstance(candidates, list) or len(candidates) < 2:
            self._json(200, {"scores": []})
            return

        ids: List[str] = []
        texts: List[str] = []
        for c in candidates:
            if not isinstance(c, dict):
                continue
            cid = c.get("id")
            text = c.get("text", "")
            if cid is None:
                continue
            ids.append(str(cid))
            texts.append(str(text)[:4000])

        if len(ids) < 2:
            self._json(200, {"scores": []})
            return

        try:
            if RERANK_BACKEND in ("ollama", "ollama_embed", "embed"):
                raw_scores = ollama_embed_rerank(query, texts)
            else:
                raw_scores = llamacpp_rerank(query, texts)
        except Exception as e:
            sys.stderr.write(f"[memory-rerank-bridge] upstream failed: {e}\n")
            self._json(502, {"error": str(e)})
            return

        scores_out = []
        for cid, sc in zip(ids, raw_scores):
            try:
                uid = str(uuid.UUID(cid))
            except ValueError:
                continue
            scores_out.append({"id": uid, "score": float(sc)})

        scores_out.sort(key=lambda x: x["score"], reverse=True)
        self._json(200, {"scores": scores_out})

    def _json(self, code: int, obj: dict[str, Any]) -> None:
        payload = json.dumps(obj).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


def main() -> None:
    server = ThreadingHTTPServer((LISTEN_HOST, LISTEN_PORT), Handler)
    upstream = (
        f"ollama embed {OLLAMA_RERANK_MODEL} @ {OLLAMA_BASE}"
        if RERANK_BACKEND in ("ollama", "ollama_embed", "embed")
        else UPSTREAM
    )
    print(
        f"memory-rerank-bridge listening http://{LISTEN_HOST}:{LISTEN_PORT}/rerank "
        f"→ {upstream}",
        file=sys.stderr,
    )
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()


if __name__ == "__main__":
    main()
