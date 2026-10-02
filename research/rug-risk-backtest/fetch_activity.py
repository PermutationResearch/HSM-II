"""Stage 2b: swaps and liquidity changes for launches, kept as per-launch summaries.

  early: every launch, launch .. decision time T = launch + 10 min  -> table `early`
         (the raw aggregates the features are computed from)
  full:  launches marked sampled=1, T+1 .. T + 24h                 -> table `outcome`
         (what the labels need)

Selecting the `full` set uses only `early` data, so it cannot leak outcomes.
Raw logs are not stored: 30 days of early activity alone is ~9M rows.

Sweeps the chain once in 30k-block windows. Each window asks only for the
launches still inside their span (topic1 = pool id, OR-list in groups), so cost
scales with windows x concurrent launches. Summaries and progress are committed
together per window, so a restart resumes cleanly.

Swap(id, sender, int128 amount0, int128 amount1, uint160 sqrtPriceX96,
     uint128 liquidity, int24 tick, uint24 fee)
  amounts are the swapper's deltas: negative = paid in, positive = received.
ModifyLiquidity(id, sender, int24 tickLower, int24 tickUpper, int256 liquidityDelta, bytes32 salt)

  python3 fetch_activity.py early|full
"""
import shutil
import sqlite3
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import rpc
from select_launches import DECISION_BLOCKS, HORIZON_BLOCKS

SWAP = "0x40e9cecb9f5f1f1c5b9c97dec2917b7ee92e57ba5563708daca94dd84ad7112f"
MODIFY = "0xf208f4912782fd25c7f114ca3723a2d5dd6f3bcc3ac8db5af63baa85f711d5ec"
POOL_MANAGER = "0x8366a39cc670b4001a1121b8f6a443a643e40951"
GROUP = 50
WORKERS = 6
MIN_FREE_BYTES = 1 * 2**30  # this script writes only small summary rows
CHECKPOINTS = {"1h": 3600 * 10, "6h": 6 * 3600 * 10, "24h": HORIZON_BLOCKS}  # blocks after T
DB = Path(__file__).parent / "data" / "pools.sqlite"

COMMON = ["n_swaps", "n_buys", "n_sells", "buy_quote", "sell_quote", "liq_added", "liq_removed",
          "n_liq_adds", "n_liq_removes"]
FIELDS = {
    "early": COMMON + ["n_tx", "last_tx", "max_buy", "first_swap_block", "p_first", "p_last", "p_max",
                       "last_sqrt", "last_liquidity"],
    "full": COMMON + ["min_price", "max_price", "price_1h", "price_6h", "price_24h", "last_liquidity",
                      "last_block"],
}
TABLE = {"early": "early", "full": "outcome"}


def signed(h, bits):
    v = int(h, 16) & ((1 << bits) - 1)
    return v - (1 << bits) if v >> (bits - 1) else v


def token_price(sqrt_price_x96, token_is_c1):
    """Token price in quote units (raw ratio; ratios of it are decimal-free)."""
    p = (sqrt_price_x96 / 2**96) ** 2  # currency1 per currency0
    if p == 0:
        return None
    return 1 / p if token_is_c1 else p


def update(mode, s, log, launch_block, token_is_c1):
    t = log["topics"]
    d = log["data"][2:]
    w = [d[i:i + 64] for i in range(0, len(d), 64)]
    block = int(log["blockNumber"], 16)
    if t[0] == MODIFY:
        delta = signed(w[2], 256)
        if delta > 0:
            s["liq_added"] += delta
            s["n_liq_adds"] += 1
        else:
            s["liq_removed"] += -delta
            s["n_liq_removes"] += 1
        return
    a0, a1 = signed(w[0], 128), signed(w[1], 128)
    sqrt_p, liquidity = int(w[2], 16), int(w[3], 16)
    tok, q = (a1, a0) if token_is_c1 else (a0, a1)
    s["n_swaps"] += 1
    if tok > 0:
        s["n_buys"] += 1
        s["buy_quote"] += -q
    else:
        s["n_sells"] += 1
        s["sell_quote"] += q
    price = token_price(sqrt_p, token_is_c1)
    s["last_liquidity"] = liquidity
    if mode == "early":
        # One transaction's logs are contiguous, so counting changes counts distinct txs.
        if log["transactionHash"] != s["last_tx"]:
            s["n_tx"] += 1
            s["last_tx"] = log["transactionHash"]
        if tok > 0:
            s["max_buy"] = max(s["max_buy"], -q)
        if price is not None:
            if s["first_swap_block"] is None:
                s["first_swap_block"], s["p_first"] = block, price
            s["p_last"] = price
            s["p_max"] = price if s["p_max"] is None else max(s["p_max"], price)
            s["last_sqrt"] = sqrt_p
        return
    if price is None:
        return
    s["min_price"] = price if s["min_price"] is None else min(s["min_price"], price)
    s["max_price"] = price if s["max_price"] is None else max(s["max_price"], price)
    t_block = launch_block + DECISION_BLOCKS
    for name, offset in CHECKPOINTS.items():
        if block <= t_block + offset:
            s[f"price_{name}"] = price
    s["last_block"] = block


def blank(mode):
    zero = set(COMMON) | {"n_tx", "max_buy"}
    return {f: (0 if f in zero else None) for f in FIELDS[mode]}


def to_db(v):
    return str(v) if isinstance(v, int) and abs(v) > 2**62 else v


def main():
    mode = sys.argv[1] if len(sys.argv) > 1 else ""
    if mode not in FIELDS:
        raise SystemExit("usage: fetch_activity.py early|full")
    fields, table = FIELDS[mode], TABLE[mode]
    db = sqlite3.connect(DB, timeout=60)
    db.execute("pragma journal_mode=wal")
    db.execute(f"create table if not exists {table} (pool_id text primary key, {', '.join(fields)})")
    db.execute("create table if not exists fetch_progress (mode text, window_lo integer, primary key (mode, window_lo))")
    launch = {p: (b, c1) for p, b, c1 in db.execute("select pool_id, block, token_is_c1 from launches")}
    if mode == "early":
        # A seeded uniform sample (launches.early_sampled): all launches would be ~18M logs.
        spans = [(p, launch[p][0], launch[p][0] + DECISION_BLOCKS)
                 for (p,) in db.execute("select pool_id from launches where early_sampled=1")]
    else:
        spans = [(p, launch[p][0] + DECISION_BLOCKS + 1, launch[p][0] + DECISION_BLOCKS + HORIZON_BLOCKS)
                 for (p,) in db.execute("select pool_id from launches where sampled=1")]
    if not spans:
        raise SystemExit("no launches selected")
    spans.sort(key=lambda s: s[1])
    span_of = {p: (a, b) for p, a, b in spans}
    summaries = {}
    text_ok = {"last_tx"}
    for r in db.execute(f"select pool_id, {', '.join(fields)} from {table}"):
        # Integers beyond SQLite's 64-bit range were stored as text.
        summaries[r[0]] = {f: (int(v) if isinstance(v, str) and f not in text_ok else v)
                           for f, v in zip(fields, r[1:])}

    lo, hi = spans[0][1], max(s[2] for s in spans)
    done = {r[0] for r in db.execute("select window_lo from fetch_progress where mode=?", (mode,))}
    windows = list(range(lo - lo % rpc.MAX_SPAN, hi + 1, rpc.MAX_SPAN))

    # Launches active in each window. Spans are sorted by start and share one
    # length, so they also end in order.
    todo, first = [], 0
    for k, w_lo in enumerate(windows):
        w_hi = w_lo + rpc.MAX_SPAN - 1
        while first < len(spans) and spans[first][2] < w_lo:
            first += 1
        active = []
        for p, a, b in spans[first:]:
            if a > w_hi:
                break
            active.append(p)
        if w_lo not in done:
            todo.append((k, w_lo, active))

    def fetch(item):
        _, w_lo, active = item
        logs = []
        for g in range(0, len(active), GROUP):
            logs += rpc.get_logs(w_lo, w_lo + rpc.MAX_SPAN - 1, [[SWAP, MODIFY], active[g:g + GROUP]],
                                 address=POOL_MANAGER)
        logs.sort(key=lambda l: (int(l["blockNumber"], 16), int(l["logIndex"], 16)))
        return logs

    # Fetch WORKERS windows at a time, but apply them strictly in window order:
    # first/last price and tx counting depend on seeing logs in chain order.
    with ThreadPoolExecutor(WORKERS) as pool:
        for b0 in range(0, len(todo), WORKERS):
            batch = todo[b0:b0 + WORKERS]
            if shutil.disk_usage(DB.parent).free < MIN_FREE_BYTES:
                raise SystemExit(f"stopping: free disk below {MIN_FREE_BYTES >> 30} GiB (resumable)")
            for (k, w_lo, active), logs in zip(batch, pool.map(fetch, batch)):
                apply_window(db, mode, fields, table, summaries, span_of, launch, k, len(windows), w_lo,
                             active, logs)
    print()


def apply_window(db, mode, fields, table, summaries, span_of, launch, k, n_windows, w_lo, active, logs):
    """Fold one window's logs (already in chain order) into the summaries; commit with progress."""
    touched = set()
    for l in logs:
        p, block = l["topics"][1], int(l["blockNumber"], 16)
        a, b = span_of[p]
        if not (a <= block <= b):
            continue
        s = summaries.setdefault(p, blank(mode))
        update(mode, s, l, launch[p][0], launch[p][1])
        touched.add(p)
    db.executemany(f"insert or replace into {table} values (?, {', '.join('?' * len(fields))})",
                   [(p, *[to_db(summaries[p][f]) for f in fields]) for p in touched])
    db.execute("insert into fetch_progress values (?, ?)", (mode, w_lo))
    db.commit()
    print(f"\rwindow {k + 1}/{n_windows}  active {len(active):>4}  logs {len(logs):>6}  "
          f"launches with activity {len(summaries):>6}  rpc calls {rpc.calls}", end="", flush=True)


if __name__ == "__main__":
    main()
