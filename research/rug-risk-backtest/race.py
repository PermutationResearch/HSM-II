"""Stage 5c: how crowded is the race, and what is left if other bots land first?

Uses the strategy sniper.py selects on TRAIN (latency 0.1 s, min liquidity $5k,
take-profit +200%, no stop, exit by 10 min). On the TEST launches:

  1. Crowd: swaps per launch in the creation block, the next ~1 s and ~5 s.
  2. Race: returns when `queue` competing swaps land ahead of your buy (and of your
     sell after a take-profit), within ~1 s of your earliest possible block.

  <venv>/bin/python race.py
"""
import sqlite3
from bisect import bisect_left
from pathlib import Path

import numpy as np

from sniper import LATENCIES, load, simulate, timeline

DB = Path(__file__).parent / "data" / "pools.sqlite"
REPORT = Path(__file__).parent / "data" / "race_report.md"
TP, SL, MIN_LIQ, SIZE = 2.0, None, 5_000, 100
QUEUES = [0, 1, 2, 3, 5, 10]


def main():
    db = sqlite3.connect(DB, timeout=60)
    launches, events, usd = load(db)
    test = launches[int(0.7 * len(launches)):]
    tls = {l[0]: timeline(l[5], l[4], events.get(l[0], [])) for l in test}
    out = []
    p = out.append
    p("# Race model: competing snipers on Robinhood Chain v4 launches (test period)\n")
    p(f"Strategy fixed from `sniper.py` train selection: min liquidity ${MIN_LIQ:,}, take-profit +{TP:.0%}, "
      f"no stop, exit by 10 min, ${SIZE} per trade.\n")

    # 1. Crowd: only launches the strategy would enter (liquidity check at 0.1 s).
    eligible = [l for l in test
                if (r := simulate(l, tls[l[0]], usd, LATENCIES["0.1 s"], TP, SL, SIZE)) and r[0] >= MIN_LIQ]
    windows = {"creation block (0 s)": (0, 1), "next ~1 s": (1, 10), "~1 s to ~5 s": (10, 50)}
    p(f"## How many swaps land early ({len(eligible):,} launches the strategy would enter)\n")
    p("| Window after pool creation | Median swaps | 75th pct | 90th pct | Launches with any |\n|---|---|---|---|---|")
    for name, (a, b) in windows.items():
        counts = []
        for l in eligible:
            blocks, kinds = tls[l[0]][0], tls[l[0]][5]
            i, j = bisect_left(blocks, l[1] + a), bisect_left(blocks, l[1] + b)
            counts.append(sum(1 for k in kinds[i:j] if k == 0))
        c = np.array(counts)
        p(f"| {name} | {np.median(c):.0f} | {np.quantile(c, .75):.0f} | {np.quantile(c, .9):.0f} | {np.mean(c > 0):.0%} |")

    # 2. Race: queue position x latency.
    rng = np.random.default_rng(0)
    p("\n## Returns when competitors land ahead of you\n")
    p("`Queue` = competing swaps ahead of your buy, and ahead of your sell after a take-profit "
      "(counted within ~1 s). 0 = you win every race.\n")
    p("| Latency | Queue | Trades | Mean return (95% bootstrap) | Median | Win rate |\n|---|---|---|---|---|---|")
    for lat_name in ("0.1 s", "1 s", "5 s"):
        for queue in QUEUES:
            r = []
            for l in test:
                x = simulate(l, tls[l[0]], usd, LATENCIES[lat_name], TP, SL, SIZE, queue=queue)
                if x and x[0] >= MIN_LIQ:
                    r.append(x[1])
            r = np.array(r)
            boots = [r[rng.integers(0, len(r), len(r))].mean() for _ in range(1000)]
            p(f"| {lat_name} | {queue} | {len(r):,} | {100 * r.mean():+.1f}% ({100 * np.quantile(boots, .025):+.1f}% "
              f"to {100 * np.quantile(boots, .975):+.1f}%) | {100 * np.median(r):+.1f}% | {100 * np.mean(r > 0):.0f}% |")
    text = "\n".join(out) + "\n"
    REPORT.write_text(text)
    print(text)


if __name__ == "__main__":
    main()
