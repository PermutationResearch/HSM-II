"""Enforce this service's writer guarantees in the private v0.0.26 build."""
from pathlib import Path
import sys

sqlite = Path(sys.argv[1]) / "pkg/sql/sqlite"


def replace(name, old, new):
    path = sqlite / name
    src = path.read_text()
    if src.count(old) != 1:
        raise SystemExit(f"Unexpected {path} source. Inspect before rebuilding.")
    path.write_text(src.replace(old, new))


# The same initializer runs on poisoned-writer replacement. A one-off PRAGMA
# on the startup connection alone would leave replacement commits at NORMAL.
replace("pool.blood", '"PRAGMA synchronous = NORMAL", foreign_keys_pragma_sql',
        '"PRAGMA synchronous = FULL", foreign_keys_pragma_sql')
end = "    (conn_new(move db, cache_cap), is_wal)"
replace("pool.blood", end, """    if !is_wal || decode_scalar_i64_rows(stmt_query_rows(mut db, "PRAGMA synchronous", [])?)? != 2 {
        fail sql.Error.Connection
    }
""" + end)
# The stock Open layer can silently fall back to the writer for all reads.
start = "pool_open_with_cache(path, options.readers, options.busy_ms, cap, options.trusted, options.scratch)?"
replace("layer.blood", "    " + start, "    let pool = " + start + """
    errdefer pool_close(move pool)
    if pool_reader_count(pool) != options.readers { fail sql.Error.Connection }
    move pool""")
