"""Stage 3: per-launch deployer + token code, and an ETH/USD price series.

  deployer   = `from` of the transaction that initialized the pool
  token code = eth_getCode at the current head (code is fixed unless the token
               is a proxy, which is itself recorded as a feature)
  ETH/USD    = sqrtPrice of the WETH/USDG v4 pool, sampled every 6 hours

Only launches with sampled=1 are enriched. Resumable.

  python3 enrich.py
"""
import sqlite3
from pathlib import Path

import rpc

DB = Path(__file__).parent / "data" / "pools.sqlite"
SWAP = "0x40e9cecb9f5f1f1c5b9c97dec2917b7ee92e57ba5563708daca94dd84ad7112f"
POOL_MANAGER = "0x8366a39cc670b4001a1121b8f6a443a643e40951"
ETH_USD_POOL = "0x54f7883914619af9105355bf83ed678bcf9f63560218ac61c9963b9503d0ba32"
SAMPLE_EVERY = 6 * 3600 * 10   # blocks
SAMPLE_SPAN = 600               # blocks searched per sample (~1 min)

# 4-byte selectors looked for as PUSH4 operands in the runtime code.
SELECTORS = {
    "owner": "8da5cb5b",               # owner()
    "renounce": "715018a6",            # renounceOwnership()
    "mint": "40c10f19",                # mint(address,uint256)
    "pause": "8456cb59",               # pause()
    "blacklist": "f9f92be4",           # blacklist(address)
    "set_fee": "69fe0e2d",             # setFee(uint256)
    "exclude_fee": "437823ec",         # excludeFromFee(address)
    "max_tx": "ec28438a",              # setMaxTxAmount(uint256)
}
EIP1967_IMPL_SLOT = "360894a13ba1a3210667c828492db98dca3e2076cc3735a920a3ca505d382bbc"


def main():
    db = sqlite3.connect(DB, timeout=60)
    db.execute("pragma journal_mode=wal")
    db.executescript("""
      create table if not exists enrich (
        pool_id text primary key, deployer text, code_size integer, is_proxy integer,
        owner integer, renounce integer, mint integer, pause integer, blacklist integer,
        set_fee integer, exclude_fee integer, max_tx integer);
      create table if not exists eth_usd (block integer primary key, usd real);
    """)

    # Token code is shared by all pools of a token, but each launch is one token.
    todo = db.execute("""select l.pool_id, l.token, p.tx from launches l join pools p using (pool_id)
                         where l.sampled=1 and l.pool_id not in (select pool_id from enrich)
                         order by l.block""").fetchall()
    for k, (pool_id, token, tx) in enumerate(todo):
        deployer = rpc.call("eth_getTransactionByHash", [tx])["from"].lower()
        code = rpc.call("eth_getCode", [token, "latest"])[2:].lower()
        flags = [int(("63" + sel) in code) for sel in SELECTORS.values()]  # 0x63 = PUSH4
        db.execute("insert into enrich values (?,?,?,?,?,?,?,?,?,?,?,?)",
                   (pool_id, deployer, len(code) // 2, int(EIP1967_IMPL_SLOT in code), *flags))
        if k % 50 == 0:
            db.commit()
            print(f"\renrich {k + 1}/{len(todo)}  rpc calls {rpc.calls}", end="", flush=True)
    db.commit()
    print()

    start, end = (db.execute(f"select value from progress where key='{k}'").fetchone()[0] for k in ("start", "end"))
    have = {r[0] for r in db.execute("select block from eth_usd")}
    for b in range(start, end, SAMPLE_EVERY):
        if b in have:
            continue
        logs = rpc.get_logs(b, b + SAMPLE_SPAN, [SWAP, ETH_USD_POOL], address=POOL_MANAGER)
        if not logs:
            continue
        sqrt_p = int(logs[-1]["data"][2 + 128: 2 + 192], 16) / 2**96
        # Pool orientation (WETH vs USDG as currency0) decides the direction of the ratio.
        c0 = db.execute("select currency0 from pools where pool_id=?", (ETH_USD_POOL,)).fetchone()
        p = sqrt_p ** 2  # currency1 per currency0, raw units
        weth_is_c0 = c0 is None or c0[0] == "0x0bd7d308f8e1639fab988df18a8011f41eacad73"
        usd = p * 1e18 / 1e6 if weth_is_c0 else (1 / p) * 1e18 / 1e6
        db.execute("insert into eth_usd values (?, ?)", (b, usd))
        db.commit()
    n, lo, hi = db.execute("select count(*), min(usd), max(usd) from eth_usd").fetchone()
    print(f"eth_usd samples {n}  range {lo}..{hi}")


if __name__ == "__main__":
    main()
