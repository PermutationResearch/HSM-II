"""Stage 5a: raw swaps + liquidity changes in the first 10 minutes of every
early-sampled launch (the uniform 8,000), for the sniper simulation.

Unlike `fetch_activity.py early` (per-launch summaries), this keeps one compact
row per event so entries and exits can be replayed in chain order. ~500k rows.

Row: kind 0 = swap (a0, a1 swapper deltas; sqrt_p, liquidity post-swap; fee in pips)
     kind 1 = ModifyLiquidity (delta = liquidityDelta)

  python3 fetch_early_raw.py
"""
import shutil
import sqlite3
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import rpc
from fetch_activity import GROUP, MODIFY, POOL_MANAGER, SWAP, WORKERS, signed
from select_launches import DECISION_BLOCKS

DB = Path(__file__).parent / "data" / "pools.sqlite"
MIN_FREE_BYTES = 3 * 2**29  # 1.5 GiB


def row(l):
    t = l["topics"]
    d = l["data"][2:]
    w = [d[i:i + 64] for i in range(0, len(d), 64)]
    base = (t[1], int(l["blockNumber"], 16), int(l["logIndex"], 16))
    if t[0] == SWAP:
        return base + (0, str(signed(w[0], 128)), str(signed(w[1], 128)), str(int(w[2], 16)),
                       str(int(w[3], 16)), int(w[5], 16), None)
    return base + (1, None, None, None, None, None, str(signed(w[2], 256)))


def main():
    db = sqlite3.connect(DB, timeout=60)
    db.execute("pragma journal_mode=wal")
    db.executescript("""
      create table if not exists early_raw (
        pool_id text, block integer, log_index integer, kind integer,
        a0 text, a1 text, sqrt_p text, liquidity text, fee integer, delta text,
        primary key (pool_id, block, log_index)) without rowid;
      create table if not exists raw_progress (window_lo integer primary key);
    """)
    spans = sorted((b, b + DECISION_BLOCKS, p) for p, b in
                   db.execute("select pool_id, block from launches where early_sampled=1"))
    span_of = {p: (a, b) for a, b, p in spans}
    done = {r[0] for r in db.execute("select window_lo from raw_progress")}
    lo, hi = spans[0][0], spans[-1][1]
    windows = list(range(lo - lo % rpc.MAX_SPAN, hi + 1, rpc.MAX_SPAN))
    todo, first = [], 0
    for w_lo in windows:
        w_hi = w_lo + rpc.MAX_SPAN - 1
        while first < len(spans) and spans[first][1] < w_lo:
            first += 1
        active = []
        for a, b, p in spans[first:]:
            if a > w_hi:
                break
            active.append(p)
        if w_lo not in done:
            todo.append((w_lo, active))

    def fetch(item):
        w_lo, active = item
        logs = []
        for g in range(0, len(active), GROUP):
            logs += rpc.get_logs(w_lo, w_lo + rpc.MAX_SPAN - 1, [[SWAP, MODIFY], active[g:g + GROUP]],
                                 address=POOL_MANAGER)
        return [r for r in map(row, logs) if span_of[r[0]][0] <= r[1] <= span_of[r[0]][1]]

    total = 0
    with ThreadPoolExecutor(WORKERS) as pool:
        for k in range(0, len(todo), WORKERS):
            if shutil.disk_usage(DB.parent).free < MIN_FREE_BYTES:
                raise SystemExit("stopping: free disk below 1.5 GiB (resumable)")
            batch = todo[k:k + WORKERS]
            for (w_lo, _), rows in zip(batch, pool.map(fetch, batch)):
                db.executemany("insert or ignore into early_raw values (?,?,?,?,?,?,?,?,?,?)", rows)
                db.execute("insert into raw_progress values (?)", (w_lo,))
                total += len(rows)
            db.commit()
            print(f"\rwindows {min(k + WORKERS, len(todo))}/{len(todo)}  rows {total:>8}  rpc calls {rpc.calls}",
                  end="", flush=True)
    print()


if __name__ == "__main__":
    main()
