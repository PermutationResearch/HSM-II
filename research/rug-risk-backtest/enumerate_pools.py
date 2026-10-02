"""Stage 1: every Uniswap v4 pool initialized on Robinhood Chain in the window.

Writes data/pools.sqlite: pools (one row per Initialize log) and anchors
(block -> timestamp, one per 30k-block chunk, for interpolating times).
Resumable: re-running continues after the last finished chunk.

  python3 enumerate_pools.py [days=30]
"""
import sqlite3
import sys
from pathlib import Path

import rpc

INITIALIZE = "0xdd466e674ea557f56295e2d0218a125ea4b4f0f6f3307b95f85e6110838d6438"
POOL_MANAGER = "0x8366a39cc670b4001a1121b8f6a443a643e40951"
BLOCKS_PER_DAY_EST = 864_000  # ~100 ms blocks; only used to pick the start block

DB = Path(__file__).parent / "data" / "pools.sqlite"


def word(data, i):
    return data[2 + 64 * i: 2 + 64 * (i + 1)]


def signed(h, bits):
    v = int(h, 16) & ((1 << bits) - 1)
    return v - (1 << bits) if v >> (bits - 1) else v


def main():
    days = float(sys.argv[1]) if len(sys.argv) > 1 else 30
    db = sqlite3.connect(DB, timeout=60)
    db.execute("pragma journal_mode=wal")
    db.executescript("""
      create table if not exists pools (
        pool_id text primary key, block integer, tx text, log_index integer,
        currency0 text, currency1 text, fee integer, tick_spacing integer,
        hooks text, sqrt_price_x96 text, tick integer);
      create table if not exists anchors (block integer primary key, ts integer);
      create table if not exists progress (key text primary key, value integer);
    """)
    head = rpc.block_number()
    start = db.execute("select value from progress where key='start'").fetchone()
    if start is None:
        start = head - int(days * BLOCKS_PER_DAY_EST)
        db.execute("insert into progress values ('start', ?)", (start,))
        db.execute("insert into progress values ('end', ?)", (head,))
        db.commit()
    else:
        start = start[0]
    end = db.execute("select value from progress where key='end'").fetchone()[0]
    done = db.execute("select value from progress where key='done'").fetchone()
    cursor = done[0] + 1 if done else start

    chunk = rpc.MAX_SPAN
    while cursor <= end:
        hi = min(cursor + chunk - 1, end)
        logs = rpc.get_logs(cursor, hi, [INITIALIZE], address=POOL_MANAGER)
        rows = []
        for l in logs:
            t, d = l["topics"], l["data"]
            rows.append((
                t[1], int(l["blockNumber"], 16), l["transactionHash"], int(l["logIndex"], 16),
                "0x" + t[2][-40:], "0x" + t[3][-40:],
                int(word(d, 0), 16), signed(word(d, 1), 24), "0x" + word(d, 2)[-40:],
                str(int(word(d, 3), 16)), signed(word(d, 4), 24),
            ))
        db.executemany("insert or ignore into pools values (?,?,?,?,?,?,?,?,?,?,?)", rows)
        db.execute("insert or ignore into anchors values (?, ?)", (cursor, rpc.block_timestamp(cursor)))
        db.execute("insert or replace into progress values ('done', ?)", (hi,))
        db.commit()
        cursor = hi + 1
        n = db.execute("select count(*) from pools").fetchone()[0]
        print(f"\rblocks {hi - start + 1:>10}/{end - start + 1}  pools {n:>7}  rpc calls {rpc.calls}", end="", flush=True)
    db.execute("insert or ignore into anchors values (?, ?)", (end, rpc.block_timestamp(end)))
    db.commit()
    print()


if __name__ == "__main__":
    main()
