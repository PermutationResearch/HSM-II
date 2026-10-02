"""Stage 2a: pick token launches from the enumerated v4 pools.

A launch is the FIRST v4 pool seen for a token, paired against a quote
currency (native ETH, WETH, or USDG), where:
  * the token was not seen in any pool during the warm-up period (so tokens
    that already existed before the window are not mistaken for launches), and
  * the pool was created at least HORIZON before the window end (so its 24h
    outcome is fully observable).

A seeded random sample of launches is marked for log fetching. Sampling is
uniform over launches, so it does not favour pools that later did well.

  python3 select_launches.py [sample=3000] [warmup_days=4]
"""
import random
import sqlite3
import sys
from pathlib import Path

DB = Path(__file__).parent / "data" / "pools.sqlite"
NATIVE = "0x0000000000000000000000000000000000000000"
WETH = "0x0bd7d308f8e1639fab988df18a8011f41eacad73"
USDG = "0x5fc5360d0400a0fd4f2af552add042d716f1d168"
QUOTES = {NATIVE: "ETH", WETH: "ETH", USDG: "USD"}
BLOCKS_PER_SEC_EST = 10
DECISION_BLOCKS = 10 * 60 * BLOCKS_PER_SEC_EST     # T = launch + 10 min
HORIZON_BLOCKS = 24 * 3600 * BLOCKS_PER_SEC_EST    # outcome window after T


def main():
    sample = int(sys.argv[1]) if len(sys.argv) > 1 else 3000
    warmup_days = float(sys.argv[2]) if len(sys.argv) > 2 else 4
    db = sqlite3.connect(DB, timeout=60)
    db.execute("pragma journal_mode=wal")
    start, end = (db.execute(f"select value from progress where key='{k}'").fetchone()[0] for k in ("start", "end"))
    warm_end = start + int(warmup_days * 86400 * BLOCKS_PER_SEC_EST)
    last_launch = end - DECISION_BLOCKS - HORIZON_BLOCKS

    seen = set()
    launches = []
    stats = {"pools": 0, "no_quote": 0, "both_quote": 0, "token_seen": 0, "warmup": 0, "too_late": 0}
    for pool_id, block, c0, c1, hooks, fee, tick_spacing in db.execute(
            "select pool_id, block, currency0, currency1, hooks, fee, tick_spacing from pools order by block, log_index"):
        stats["pools"] += 1
        q0, q1 = c0 in QUOTES, c1 in QUOTES
        if q0 and q1:
            stats["both_quote"] += 1
            continue
        if not (q0 or q1):
            stats["no_quote"] += 1
            for c in (c0, c1):
                seen.add(c)
            continue
        token, quote = (c1, c0) if q0 else (c0, c1)
        if token in seen:
            stats["token_seen"] += 1
            continue
        seen.add(token)
        if block < warm_end:
            stats["warmup"] += 1
            continue
        if block > last_launch:
            stats["too_late"] += 1
            continue
        launches.append((pool_id, token, quote, QUOTES[quote], int(q0), block, hooks, fee, tick_spacing))

    rng = random.Random(20260930)
    chosen = set(p[0] for p in rng.sample(launches, min(sample, len(launches))))
    db.executescript("""
      drop table if exists launches;
      create table launches (
        pool_id text primary key, token text, quote text, quote_kind text,
        token_is_c1 integer, block integer, hooks text, fee integer, tick_spacing integer,
        sampled integer);
    """)
    db.executemany("insert into launches values (?,?,?,?,?,?,?,?,?,?)",
                   [l + (int(l[0] in chosen),) for l in launches])
    db.commit()
    print(stats)
    print(f"launches {len(launches)}  sampled {len(chosen)}  window blocks {start}..{end}  launch blocks {warm_end}..{last_launch}")
    for hooks, n in db.execute("select hooks, count(*) from launches group by hooks order by 2 desc limit 8"):
        print(f"  hooks {hooks}  {n}")
    for kind, n in db.execute("select quote_kind, count(*) from launches group by 1"):
        print(f"  quote {kind}  {n}")


if __name__ == "__main__":
    main()
