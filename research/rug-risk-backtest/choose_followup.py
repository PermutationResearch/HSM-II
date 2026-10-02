"""Stage 2c: mark which launches get the 24h follow-up (sampled=1).

Eligible: >= 3 swaps and >= 1 buy by decision time T (early data only, so no
outcome leaks into the choice). If more are eligible than CAP, a seeded
uniform sample is taken.

  python3 choose_followup.py [cap=4000]
"""
import random
import sqlite3
import sys
from pathlib import Path

DB = Path(__file__).parent / "data" / "pools.sqlite"


def main():
    cap = int(sys.argv[1]) if len(sys.argv) > 1 else 4000
    db = sqlite3.connect(DB, timeout=60)
    db.execute("pragma journal_mode=wal")
    # Restricted to the uniform early sample: early rows for other launches exist
    # only for the windows swept before sampling was introduced.
    eligible = [p for (p,) in db.execute("""
        select e.pool_id from early e join launches l using (pool_id)
        where l.early_sampled = 1 and e.n_swaps >= 3 and e.n_buys >= 1 order by e.pool_id""")]
    chosen = random.Random(20260930).sample(eligible, min(cap, len(eligible)))
    db.execute("update launches set sampled = 0")
    db.executemany("update launches set sampled = 1 where pool_id = ?", [(p,) for p in chosen])
    db.commit()
    total = db.execute("select count(*) from launches where early_sampled = 1").fetchone()[0]
    traded = db.execute("""select count(*) from early e join launches l using (pool_id)
                           where l.early_sampled = 1 and e.n_swaps >= 1""").fetchone()[0]
    print(f"launches {total}  traded by T {traded}  eligible {len(eligible)}  chosen {len(chosen)}")


if __name__ == "__main__":
    main()
