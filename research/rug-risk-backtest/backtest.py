"""Stage 4: build features at decision time T, labels over T..T+24h, and backtest.

Decision time T = pool initialization + 10 minutes. Features use only events at
or before T. Labels use only the `outcome` summary for T+1 .. T+24h.

  bad = (>= 80% of the liquidity in place at T, plus later adds, removed after T)
        or (price at T+24h <= 10% of the price at T)

Train on the oldest 70% of launches (by T), test on the newest 30%, after
dropping training launches whose label window reaches into the test period.

  <venv>/bin/python backtest.py
"""
import math
import sqlite3
from bisect import bisect_left
from collections import defaultdict
from pathlib import Path

import numpy as np
from sklearn.ensemble import HistGradientBoostingClassifier
from sklearn.linear_model import LogisticRegression
from sklearn.metrics import roc_auc_score
from sklearn.preprocessing import StandardScaler
from sklearn.tree import DecisionTreeClassifier

from select_launches import DECISION_BLOCKS, HORIZON_BLOCKS

DB = Path(__file__).parent / "data" / "pools.sqlite"
REPORT = Path(__file__).parent / "data" / "report.md"
MIN_SWAPS_T = 3
MIN_LIQ_USD_T = 100.0
RUG_LIQ_FRAC = 0.8
CRASH_RATIO = 0.1
RETURN_CAP = 9.0          # winsorize 24h returns at +900% (10x) for means
TOP_HOOKS = 6


def price(sqrt_p, token_is_c1):
    p = (int(sqrt_p) / 2**96) ** 2
    return None if p == 0 else (1 / p if token_is_c1 else p)


def quote_reserve_raw(sqrt_p, liquidity, token_is_c1):
    """Virtual reserve of the quote currency at the current price (in-range liquidity)."""
    s = int(sqrt_p) / 2**96
    if s == 0:
        return 0.0
    L = int(liquidity)
    return L / s if token_is_c1 else L * s   # quote is currency0 when token is currency1


def build_rows(db):
    """One row per modeled launch: features at T, label and return over T..T+24h, diagnostics."""
    eth_blocks, eth_usd = zip(*db.execute("select block, usd from eth_usd order by block"))

    def usd_per_quote_raw(kind, block):
        if kind == "USD":
            return 1e-6                       # USDG, 6 decimals
        i = min(bisect_left(eth_blocks, block), len(eth_blocks) - 1)
        return eth_usd[i] * 1e-18            # ETH/WETH, 18 decimals

    launches = {r[0]: r for r in db.execute("""
        select l.pool_id, l.token_is_c1, l.block, l.quote_kind, l.hooks, l.fee, p.sqrt_price_x96,
               e.deployer, e.code_size, e.is_proxy, e.owner, e.renounce, e.mint, e.pause,
               e.blacklist, e.set_fee, e.exclude_fee, e.max_tx
        from launches l join pools p using (pool_id) join enrich e using (pool_id)
        where l.sampled = 1""")}
    outcome = {r[0]: r for r in db.execute(
        "select pool_id, n_swaps, liq_added, liq_removed, min_price, price_24h from outcome")}
    early = {r[0]: r[1:] for r in db.execute("""
        select pool_id, n_swaps, n_buys, n_sells, buy_quote, sell_quote, liq_added, liq_removed,
               n_liq_adds, n_liq_removes, n_tx, max_buy, first_swap_block, p_first, p_last, p_max,
               last_sqrt, last_liquidity from early""")}
    hook_rank = [h for (h,) in db.execute(
        "select hooks from launches group by hooks order by count(*) desc limit ?", (TOP_HOOKS,))]

    rows = []
    for pool_id, L in launches.items():
        (_, c1, b0, qkind, hooks, fee, sqrt_init, deployer, code_size, is_proxy, *code_flags) = L
        t_block = b0 + DECISION_BLOCKS
        usd = usd_per_quote_raw(qkind, t_block)
        if pool_id not in early:
            continue
        (swaps, buys, sells, buy_q, sell_q, added, removed, n_add, n_rem, n_tx, max_buy,
         first_swap_block, p_first, p_last, p_max, last_sqrt, last_liq) = [
            int(v) if isinstance(v, str) else v for v in early[pool_id]]
        if swaps < MIN_SWAPS_T or buys == 0 or p_last is None:
            continue
        # Already rugged before T (>= 80% of added LP removed in the first 10 min):
        # nothing is left to buy, so there is no decision to make. Keeping these
        # would label a dead pool "not bad" and teach "liquidity removed = safe".
        if added and removed >= RUG_LIQ_FRAC * added:
            continue
        liq_usd_t = quote_reserve_raw(last_sqrt, last_liq, c1) * usd
        if liq_usd_t < MIN_LIQ_USD_T:
            continue
        o = outcome.get(pool_id)
        n_after, add_after, rem_after, min_after, p24 = (0, 0, 0, None, None) if o is None else (
            o[1], int(o[2] or 0), int(o[3] or 0), o[4], o[5])
        lp_at_t = max(added - removed, 0)
        rug_liq = lp_at_t > 0 and rem_after >= RUG_LIQ_FRAC * (lp_at_t + add_after)
        p_end = p24 if p24 is not None else p_last
        ratio = p_end / p_last
        bad = rug_liq or ratio <= CRASH_RATIO
        ret = -1.0 if rug_liq else ratio - 1.0
        p_init = price(sqrt_init, c1)
        buy_usd, sell_usd = buy_q * usd, sell_q * usd
        feats = {
            "log_swaps": math.log1p(swaps),
            "log_txs": math.log1p(n_tx),
            "buy_frac_swaps": buys / swaps,
            "log_buy_usd": math.log1p(max(buy_usd, 0)),
            "log_sell_usd": math.log1p(max(sell_usd, 0)),
            "sell_frac_usd": sell_usd / (buy_usd + sell_usd) if buy_usd + sell_usd > 0 else 0,
            "max_buy_share": max_buy / buy_q if buy_q > 0 else 0,
            "first_swap_delay_s": (first_swap_block - b0) / 10,
            "sniped_same_block": int(first_swap_block == b0),
            "log_pT_over_init": math.log(p_last / p_init) if p_init else 0,
            "log_pT_over_first": math.log(p_last / p_first),
            "log_peak_over_pT": math.log(p_max / p_last),
            "log_liq_usd_T": math.log1p(liq_usd_t),
            "n_liq_adds": n_add,
            "n_liq_removes": n_rem,
            "removed_frac_T": removed / added if added else 0,
            "quote_is_usd": int(qkind == "USD"),
            "dynamic_fee": int(bool(fee & 0x800000)),
            "static_fee_bps": 0 if fee & 0x800000 else fee / 100,
            "log_code_size": math.log1p(code_size),
            "is_proxy": is_proxy,
            **{f"code_{n}": v for n, v in zip(
                ["owner", "renounce", "mint", "pause", "blacklist", "set_fee", "exclude_fee", "max_tx"], code_flags)},
            **{f"hook_{i}": int(hooks == h) for i, h in enumerate(hook_rank)},
        }
        rows.append({"pool_id": pool_id, "t_block": t_block, "deployer": deployer, "feats": feats,
                     "bad": int(bad), "rug_liq": int(rug_liq), "ret": ret, "liq_usd_t": liq_usd_t,
                     "sell_frac": feats["sell_frac_usd"],
                     # diagnostics, not model inputs
                     "hooks": hooks, "crash": int(ratio <= CRASH_RATIO), "ratio": ratio,
                     "n_after": n_after, "lp_at_t": lp_at_t, "add_after": add_after,
                     "rem_after": rem_after, "added_T": added, "removed_T": removed})

    # Deployer history: earlier launches by the same wallet, and how many of those
    # were already known to be bad before this launch's T (their T+24h < this T).
    rows.sort(key=lambda r: r["t_block"])
    history = defaultdict(list)
    for r in rows:
        past = history[r["deployer"]]
        known = [p for p in past if p["t_block"] + HORIZON_BLOCKS < r["t_block"]]
        r["feats"]["deployer_prior_launches"] = len(past)
        r["feats"]["deployer_prior_bad"] = sum(p["bad"] for p in known)
        r["feats"]["deployer_prior_bad_frac"] = (sum(p["bad"] for p in known) / len(known)) if known else 0
        past.append(r)
    return rows


def evaluate(rows, X, y, names, idx, title, out):
    """Time split inside `idx`, fit the models, and append one report section."""
    p = out.append
    t = np.array([rows[i]["t_block"] for i in idx])
    cut = int(0.7 * len(idx))
    train = idx[:cut][t[:cut] + HORIZON_BLOCKS < t[cut]]   # purge labels overlapping test
    test = idx[cut:]
    yt = y[test]
    raw = np.array([rows[i]["ret"] for i in test])
    capped = np.clip(raw, -1, RETURN_CAP)

    scaler = StandardScaler().fit(X[train])
    models = {
        "logistic regression": LogisticRegression(max_iter=5000, C=0.5, class_weight="balanced"),
        "decision tree (depth 4)": DecisionTreeClassifier(max_depth=4, min_samples_leaf=20, class_weight="balanced",
                                                          random_state=0),
        "boosted trees (upper bound)": HistGradientBoostingClassifier(max_iter=300, learning_rate=0.05,
                                                                      random_state=0),
    }
    scores = {"pump only (price at T / first swap)": X[test, names.index("log_pT_over_first")]}
    for name, m in models.items():
        Xt = scaler.transform(X) if "logistic" in name else X
        m.fit(Xt[train], y[train])
        scores[name] = m.predict_proba(Xt[test])[:, 1]

    rng = np.random.default_rng(0)
    boot = [rng.integers(0, len(test), len(test)) for _ in range(1000)]

    def auc_ci(s):
        vals = [roc_auc_score(yt[b], s[b]) for b in boot if 0 < yt[b].sum() < len(b)]
        return roc_auc_score(yt, s), np.quantile(vals, 0.025), np.quantile(vals, 0.975)

    def strat(passed):
        n = passed.sum()
        if n == 0:
            return "0 | n/a | n/a | n/a"
        return (f"{n} | {100 * yt[passed].mean():.1f}% | {100 * np.median(raw[passed]):+.1f}% | "
                f"{100 * capped[passed].mean():+.1f}%")

    p(f"\n## {title}\n")
    p(f"Train {len(train):,} (oldest, purged) / test {len(test):,} (newest). Bad rate: train "
      f"{100 * y[train].mean():.1f}%, test {100 * yt.mean():.1f}%.\n")
    p("| Ranking (test) | ROC AUC | 95% bootstrap interval |\n|---|---|---|")
    for name, sc in scores.items():
        a, lo, hi = auc_ci(sc)
        p(f"| {name} | {a:.3f} | {lo:.3f} to {hi:.3f} |")
    p("\n| Strategy (test) | Bought | Bad among bought | Median 24h return | Mean 24h return (capped) |\n|---|---|---|---|---|")
    p(f"| No guard (buy all) | {strat(np.ones(len(test), bool))} |")
    feat = lambda n: np.array([rows[i]["feats"][n] for i in test])
    p(f"| Rule: liquidity at T >= $1,000 | {strat(np.expm1(feat('log_liq_usd_T')) >= 1000)} |")
    p(f"| Rule: sells < 50% of volume by T | {strat(feat('sell_frac_usd') < 0.5)} |")
    p(f"| Rule: deployer has no known bad launch | {strat(feat('deployer_prior_bad') == 0)} |")
    p(f"| Rule: price at T < 1.5x first swap | {strat(np.exp(feat('log_pT_over_first')) < 1.5)} |")
    # Block by rank, not by score threshold: tree scores are heavily tied, and a
    # threshold would block all or nothing. Ties are broken by a seeded shuffle.
    tiebreak = np.random.default_rng(1).random(len(test))
    for name, sc in scores.items():
        if name.startswith("pump only"):
            continue
        riskiest_first = np.lexsort((tiebreak, -sc))
        for block in (0.25, 0.5):
            passed = np.ones(len(test), bool)
            passed[riskiest_first[:int(block * len(test))]] = False
            p(f"| {name}: block riskiest {int(block * 100)}% | {strat(passed)} |")
    return models["logistic regression"]


def main():
    db = sqlite3.connect(DB, timeout=60)  # WAL needs a writable -shm even for reads
    rows = build_rows(db)
    names = list(rows[0]["feats"])
    X = np.array([[r["feats"][n] for n in names] for r in rows], dtype=float)
    y = np.array([r["bad"] for r in rows])
    ret = np.array([r["ret"] for r in rows])
    pump = np.exp(X[:, names.index("log_pT_over_first")])
    bought_usd = np.expm1(X[:, names.index("log_buy_usd")])

    out = []
    p = out.append
    p("# Rug-risk guard backtest: Robinhood Chain, Uniswap v4 launches\n")
    p(f"- Pools created in 30 days: {db.execute('select count(*) from pools').fetchone()[0]:,}. Token launches: "
      f"{db.execute('select count(*) from launches').fetchone()[0]:,}. Uniform sample for the first 10 minutes: "
      f"{db.execute('select count(*) from launches where early_sampled=1').fetchone()[0]:,}. "
      f"Followed for 24h (>= 3 swaps and a buy by T): "
      f"{db.execute('select count(*) from launches where sampled=1').fetchone()[0]:,}.")
    p(f"- Modeled: {len(rows):,} (>= ${MIN_LIQ_USD_T:.0f} quote liquidity at T, not already rugged before T).")
    p(f"- Decision time T = pool creation + 10 min. Bad = >= {RUG_LIQ_FRAC:.0%} of liquidity removed after T, "
      f"or price at T+24h <= {CRASH_RATIO:.0%} of the price at T.")
    p(f"- Return = $1 bought at the T price, held 24h; a liquidity pull counts as -100%. No slippage, fees or gas. "
      f"Means are winsorized at +{RETURN_CAP * 100:.0f}%.")
    p("\n## Pump by T vs. outcome (all modeled launches)\n")
    p("| Price at T / first swap price | Launches | Bad | Median 24h return |\n|---|---|---|---|")
    for lo, hi in ((0, 1.01), (1.01, 1.5), (1.5, 2), (2, 5), (5, math.inf)):
        g = (pump >= lo) & (pump < hi)
        if g.any():
            p(f"| {lo:g}x to {hi:g}x | {g.sum():,} | {100 * y[g].mean():.1f}% | {100 * np.median(ret[g]):+.1f}% |")

    order = np.arange(len(rows))  # rows are sorted by T
    lr = evaluate(rows, X, y, names, order, "All modeled launches", out)
    evaluate(rows, X, y, names, order[bought_usd >= 1000], "Launches with >= $1,000 bought by T", out)
    evaluate(rows, X, y, names, order[pump >= 1.5], "Launches pumped >= 1.5x by T", out)

    top = np.argsort(-np.abs(lr.coef_[0]))[:12]
    p("\n## Largest logistic-regression weights, all modeled launches (standardized; + = riskier)\n")
    p("| Feature | Weight |\n|---|---|")
    for i in top:
        p(f"| {names[i]} | {lr.coef_[0][i]:+.3f} |")
    text = "\n".join(out) + "\n"
    REPORT.write_text(text)
    print(text)


if __name__ == "__main__":
    main()
