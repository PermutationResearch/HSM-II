"""Stage 2a': mark a seeded uniform sample of launches for the early fetch.

Fetching the first 10 minutes of all ~106k launches is ~18M logs; a uniform
sample keeps the population unbiased at a fraction of the cost.

  python3 sample_early.py [n=8000]
"""
import random
import sqlite3
import sys
from pathlib import Path

DB = Path(__file__).parent / "data" / "pools.sqlite"


def main():
    n = int(sys.argv[1]) if len(sys.argv) > 1 else 8000
    db = sqlite3.connect(DB, timeout=60)
    db.execute("pragma journal_mode=wal")
    if "early_sampled" not in [r[1] for r in db.execute("pragma table_info(launches)")]:
        db.execute("alter table launches add column early_sampled integer default 0")
    ids = [p for (p,) in db.execute("select pool_id from launches order by pool_id")]
    chosen = random.Random(20260930).sample(ids, min(n, len(ids)))
    db.execute("update launches set early_sampled = 0")
    db.executemany("update launches set early_sampled = 1 where pool_id = ?", [(p,) for p in chosen])
    db.commit()
    print(f"launches {len(ids)}  early-sampled {len(chosen)}")


if __name__ == "__main__":
    main()
