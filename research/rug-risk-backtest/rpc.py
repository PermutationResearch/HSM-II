"""Paced JSON-RPC client for Robinhood Chain (stdlib only).

The official endpoint serves topic-only eth_getLogs over <= 30,000 blocks and
<= 10,000 logs per call, and rate-limits near 10 req/s. Calls here are paced to
RPS, retried with backoff on 429/5xx/timeouts, and get_logs halves its range when
a window matches too many logs.
"""
import json
import os
import threading
import time
import urllib.error
import urllib.request

URL = "https://rpc.mainnet.chain.robinhood.com"
RPS = float(os.environ.get("RPC_RPS", "6"))  # the endpoint rate-limits near 10 req/s
MAX_SPAN = 30_000

_next_slot = 0.0
_lock = threading.Lock()
calls = 0


def _pace():
    """Reserve the next request slot; safe to call from several threads."""
    global _next_slot, calls
    with _lock:
        now = time.monotonic()
        slot = max(now, _next_slot)
        _next_slot = slot + 1.0 / RPS
        calls += 1
    if slot > now:
        time.sleep(slot - now)


class RpcError(Exception):
    pass


def call(method, params, retries=12):
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).encode()
    delay = 1.0
    for attempt in range(retries):
        _pace()
        try:
            req = urllib.request.Request(URL, body, {"content-type": "application/json", "user-agent": "rug-risk-backtest/0.1"})
            with urllib.request.urlopen(req, timeout=60) as resp:
                data = json.loads(resp.read())
        except urllib.error.HTTPError as e:
            if e.code in (429, 500, 502, 503, 504) and attempt + 1 < retries:
                time.sleep(delay)
                delay = min(delay * 2, 60)
                continue
            raise RpcError(f"{method}: HTTP {e.code}") from e
        except (urllib.error.URLError, TimeoutError, ConnectionError) as e:
            if attempt + 1 < retries:
                time.sleep(delay)
                delay = min(delay * 2, 60)
                continue
            raise RpcError(f"{method}: {e}") from e
        if "error" in data:
            raise RpcError(f"{method}: {data['error']}")
        return data["result"]
    raise RpcError(f"{method}: retries exhausted")


def block_number():
    return int(call("eth_blockNumber", []), 16)


def block_timestamp(n):
    return int(call("eth_getBlockByNumber", [hex(n), False])["timestamp"], 16)


def get_logs(from_block, to_block, topics, address=None):
    """All logs in [from_block, to_block]; splits on span or result-size limits."""
    out = []
    stack = [(from_block, to_block)]
    while stack:
        lo, hi = stack.pop()
        if hi - lo + 1 > MAX_SPAN:
            mid = (lo + hi) // 2
            stack += [(mid + 1, hi), (lo, mid)]
            continue
        flt = {"fromBlock": hex(lo), "toBlock": hex(hi), "topics": topics}
        if address:
            flt["address"] = address
        try:
            out += call("eth_getLogs", [flt])
        except RpcError as e:
            if ("exceeds limit" in str(e) or "timed out" in str(e)) and hi > lo:
                mid = (lo + hi) // 2
                stack += [(mid + 1, hi), (lo, mid)]
                continue
            raise
    return out
