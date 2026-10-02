"""Stage 5b: can an OUTSIDE sniper capture the early-launch gains?

Universe: every launch in the uniform early sample (launches.early_sampled), so
nothing about a launch's later traction is used to pick it.

A trade:
  entry  Your buy lands LATENCY blocks after pool creation. It sees the pool
         state from events in earlier blocks only. No liquidity -> no trade.
         Skipped if quote-side liquidity at entry < MIN_LIQ (observable then).
  fill   Uniswap v3/v4 in-range math on the pool's (sqrtPrice, liquidity) plus the
         pool fee from the latest swap (hook-charged fees are invisible; see caveats).
  exit   Trigger on the first event where the mark price reaches +TP or -SL vs the
         entry mark, or a liquidity removal of >= 50% of active liquidity (a bot
         would bail). The sell lands LATENCY blocks after the trigger, at the state
         then. Otherwise a time stop at 10 min after creation. A pulled pool
         returns ~nothing.
  cost   Price impact is charged on both legs against the market state, ignoring
         that our own buy lifted the price we later sell into: conservative.

Strategy (latency, TP, SL, min liquidity) is chosen on the oldest 70% of launches
and reported on the newest 30%.

  <venv>/bin/python sniper.py
"""
import math
import sqlite3
from bisect import bisect_left
from pathlib import Path

import numpy as np

from select_launches import DECISION_BLOCKS

DB = Path(__file__).parent / "data" / "pools.sqlite"
REPORT = Path(__file__).parent / "data" / "sniper_report.md"
LATENCIES = {"0.1 s": 1, "1 s": 10, "5 s": 50, "30 s": 300}   # blocks (~0.1 s each)
TAKE_PROFITS = [0.25, 0.5, 1.0, 2.0, None]
STOP_LOSSES = [None, 0.5]
MIN_LIQS = [0, 1_000, 5_000]
SIZES = [100, 1_000]
LIQ_BAIL = 0.5
QUEUE_WINDOW = 10   # blocks (~1 s): competitors counted only if they land this close to you
MIN_TRAIN_TRADES = 100
Q96 = 2**96


def load(db):
    eth_blocks, eth_usd = zip(*db.execute("select block, usd from eth_usd order by block"))

    def usd_per_raw(kind, block):
        if kind == "USD":
            return 1e-6
        return eth_usd[min(bisect_left(eth_blocks, block), len(eth_blocks) - 1)] * 1e-18

    launches = db.execute("""select l.pool_id, l.block, l.token_is_c1, l.quote_kind, l.fee, p.sqrt_price_x96
                             from launches l join pools p using (pool_id)
                             where l.early_sampled = 1 order by l.block""").fetchall()
    events = {}
    for pool_id, block, kind, a0, a1, sqrt_p, liq, fee, delta in db.execute(
            "select pool_id, block, kind, a0, a1, sqrt_p, liquidity, fee, delta from early_raw "
            "order by pool_id, block, log_index"):
        events.setdefault(pool_id, []).append((block, kind, sqrt_p, liq, fee, delta))
    return launches, events, usd_per_raw


def timeline(sqrt_init, static_fee, evs):
    """(blocks, sqrtP, L, fee, removal_frac, kind) after each event, starting from pool creation."""
    s, L = int(sqrt_init) / Q96, 0.0
    fee = None if static_fee & 0x800000 else static_fee / 1e6
    blocks, S, Ls, F, R, K = [], [], [], [], [], []
    for block, kind, sqrt_p, liq, f, delta in evs:
        removal = 0.0
        if kind == 0:
            s, L = int(sqrt_p) / Q96, float(int(liq))
            fee = f / 1e6 if f else fee
        else:
            d = float(int(delta))
            if d < 0 and L > 0:
                removal = min(-d / L, 1.0)
            L = max(L + d, 0.0)
        blocks.append(block); S.append(s); Ls.append(L); F.append(fee); R.append(removal); K.append(kind)
    return blocks, S, Ls, F, R, K


def state_before(tl, block, init):
    """Pool state from events in blocks < block (index -1 = creation state)."""
    i = bisect_left(tl[0], block) - 1
    if i < 0:
        return init
    return tl[1][i], tl[2][i], tl[3][i]


def behind_queue(tl, base, queue, window_end, init, token_is_c1, want_up):
    """Index and state after the queue-th COMPETING swap past event index `base`
    (-1 = creation), counting only swaps in blocks < window_end. Competitors move the
    price your way first: buys (price up) ahead of your buy, sells (price down) ahead
    of your sell. With fewer competitors you land behind the last one; with none you
    stay at `base`. Stepping past other events without a competitor would let the
    model enter at states a queue-0 trader could not reach."""
    hit, seen, k = base, 0, base
    prev = tl[1][base] if base >= 0 else init[0]
    while seen < queue and k + 1 < len(tl[0]) and tl[0][k + 1] < window_end:
        k += 1
        cur = tl[1][k]
        if tl[5][k] == 0 and cur > 0 and prev > 0 and (mark(cur, token_is_c1) > mark(prev, token_is_c1)) == want_up:
            seen += 1
            hit = k
        prev = cur
    if hit < 0:
        return hit, init
    return hit, (tl[1][hit], tl[2][hit], tl[3][hit])


def buy(s, L, q, token_is_c1, fee):
    """Quote in (raw) -> token out (raw), in-range v3/v4 math."""
    qn = q * (1 - fee)
    if token_is_c1:                      # quote is currency0: 1/sqrtP rises by qn/L
        s2 = 1 / (1 / s + qn / L)
        return L * (s - s2)
    s2 = s + qn / L                      # quote is currency1
    return L * (1 / s - 1 / s2)


def sell(s, L, tokens, token_is_c1, fee):
    """Token in (raw) -> quote out (raw)."""
    if L <= 0:
        return 0.0
    tn = tokens * (1 - fee)
    if token_is_c1:                      # token is currency1: sqrtP rises
        s2 = s + tn / L
        return L * (1 / s - 1 / s2)
    s2 = 1 / (1 / s + tn / L)            # token is currency0
    return L * (s - s2)


def mark(s, token_is_c1):
    p = s * s
    return 1 / p if token_is_c1 else p


def quote_reserve(s, L, token_is_c1):
    return L / s if token_is_c1 else L * s


def simulate(launch, tl, usd_per_raw, lat, tp, sl, size_usd, queue=0):
    """Return (entry liquidity USD, return) or None if no trade was possible.

    queue = competing swaps that land ahead of your buy, and ahead of your sell after
    a trigger, within QUEUE_WINDOW blocks of your earliest possible block.
    queue=0 means you win every race."""
    pool_id, b0, c1, qkind, static_fee, sqrt_init = launch
    init = (int(sqrt_init) / Q96, 0.0, None if static_fee & 0x800000 else static_fee / 1e6)
    t_end = b0 + DECISION_BLOCKS
    entry_base = bisect_left(tl[0], b0 + lat) - 1
    entry_idx, (s, L, fee) = behind_queue(tl, entry_base, queue, b0 + lat + QUEUE_WINDOW, init, c1, True)
    if L <= 0 or s <= 0:
        return None
    fee = 0.01 if fee is None else fee   # dynamic-fee pool with no swap yet: assume 1%
    k = usd_per_raw(qkind, b0)
    liq_usd = quote_reserve(s, L, c1) * k
    q = size_usd / k
    tokens = buy(s, L, q, c1, fee)
    if tokens <= 0:
        return None
    p0 = mark(s, c1)
    exit_block = t_end
    blocks, S, Ls, _, R, _ = tl
    for i in range(entry_idx + 1, len(blocks)):
        if blocks[i] > t_end:
            break
        p = mark(S[i], c1) if S[i] > 0 else 0
        hit_tp = tp is not None and p >= p0 * (1 + tp)
        hit_sl = sl is not None and p <= p0 * (1 - sl)
        if hit_tp or hit_sl or R[i] >= LIQ_BAIL:
            exit_block = blocks[i] + lat
            break
    if exit_block == t_end:   # time stop: no data after T, so no exit queue can be modelled
        s2, L2, fee2 = state_before(tl, t_end, init)
    else:
        exit_base = bisect_left(tl[0], exit_block + 1) - 1
        _, (s2, L2, fee2) = behind_queue(tl, exit_base, queue, exit_block + 1 + QUEUE_WINDOW, init, c1, False)
    out = sell(s2, L2, tokens, c1, fee2 if fee2 is not None else fee)
    return liq_usd, out / q - 1


def stats(r):
    r = np.asarray(r)
    if len(r) == 0:
        return None
    top = np.sort(r)[::-1]
    trimmed = top[max(1, len(r) // 100):]           # drop the best 1% of trades
    return {"n": len(r), "mean": r.mean(), "median": float(np.median(r)), "win": float((r > 0).mean()),
            "mean_ex_top1pct": trimmed.mean() if len(trimmed) else float("nan"), "best": top[0]}


def fmt(s):
    if s is None:
        return "0 | | | | |"
    return (f"{s['n']} | {100 * s['mean']:+.1f}% | {100 * s['median']:+.1f}% | {100 * s['win']:.0f}% | "
            f"{100 * s['mean_ex_top1pct']:+.1f}% | {s['best']:+.1f}x")


def main():
    db = sqlite3.connect(DB, timeout=60)
    launches, events, usd_per_raw = load(db)
    tls = {l[0]: timeline(l[5], l[4], events.get(l[0], [])) for l in launches}
    cut = int(0.7 * len(launches))
    split = {l[0]: ("train" if i < cut else "test") for i, l in enumerate(launches)}

    results = {}   # (lat_name, tp, sl, size) -> list of (pool_id, liq_usd, ret)
    for size in SIZES:
        for lat_name, lat in LATENCIES.items():
            for tp in TAKE_PROFITS:
                for sl in STOP_LOSSES:
                    res = []
                    for l in launches:
                        r = simulate(l, tls[l[0]], usd_per_raw, lat, tp, sl, size)
                        if r is not None:
                            res.append((l[0], *r))
                    results[(lat_name, tp, sl, size)] = res

    def subset(res, part, min_liq):
        return [r for p, liq, r in res if split[p] == part and liq >= min_liq]

    grid = []
    for (lat_name, tp, sl, size), res in results.items():
        if size != 100:
            continue
        for min_liq in MIN_LIQS:
            tr = stats(subset(res, "train", min_liq))
            if tr and tr["n"] >= MIN_TRAIN_TRADES:
                grid.append((tr["mean"], lat_name, tp, sl, min_liq, tr))
    grid.sort(key=lambda g: g[0], reverse=True)

    out = []
    p = out.append
    lab = lambda tp, sl, ml: (f"TP {'none' if tp is None else f'+{tp:.0%}'}, "
                              f"SL {'none' if sl is None else f'-{sl:.0%}'}, min liq ${ml:,}")
    head = "| Strategy | Trades | Mean | Median | Win rate | Mean without best 1% | Best trade |\n|---|---|---|---|---|---|---|"
    p("# Outside sniper backtest: Robinhood Chain v4 launches\n")
    p(f"- Universe: {len(launches):,} launches (uniform sample), train = oldest {cut:,}, test = newest "
      f"{len(launches) - cut:,}. $100 per trade unless noted. Exit by 10 min after creation.")
    p("- Costs: pool fee from the latest swap (1% if unknown) and price impact on both legs; hook-charged fees "
      "not modelled. No gas (Robinhood Chain gas is well under a cent).\n")
    p("## Best 5 strategies on TRAIN, and the same strategies on TEST\n")
    p(head)
    for _, lat_name, tp, sl, ml, tr in grid[:5]:
        te = stats(subset(results[(lat_name, tp, sl, 100)], "test", ml))
        p(f"| train: {lat_name}, {lab(tp, sl, ml)} | {fmt(tr)} |")
        p(f"| **test**: same | {fmt(te)} |")
    best = grid[0]
    _, lat_b, tp_b, sl_b, ml_b, _ = best
    p("\n## Chosen strategy on TEST: latency sensitivity\n")
    p(head)
    for lat_name in LATENCIES:
        p(f"| {lat_name}, {lab(tp_b, sl_b, ml_b)} | {fmt(stats(subset(results[(lat_name, tp_b, sl_b, 100)], 'test', ml_b)))} |")
    p("\n## Chosen strategy on TEST: trade size\n")
    p(head)
    for size in SIZES:
        p(f"| ${size:,}: {lat_b}, {lab(tp_b, sl_b, ml_b)} | {fmt(stats(subset(results[(lat_b, tp_b, sl_b, size)], 'test', ml_b)))} |")
    p("\n## Simple reference strategies on TEST ($100, no liquidity filter)\n")
    p(head)
    for lat_name in LATENCIES:
        p(f"| {lat_name}, hold to 10 min | {fmt(stats(subset(results[(lat_name, None, None, 100)], 'test', 0)))} |")
    text = "\n".join(out) + "\n"
    REPORT.write_text(text)
    print(text)


if __name__ == "__main__":
    main()
