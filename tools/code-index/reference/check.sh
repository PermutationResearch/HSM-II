#!/usr/bin/env bash
# Fails when the FTLC reference checker and code-index disagree on file hashes,
# chunk hashes, or literal grep lines.
#   bash tools/code-index/reference/check.sh
#   CODE_INDEX_BIN=path bash tools/code-index/reference/check.sh --root crates
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)
root=$repo/crates
bin=${CODE_INDEX_BIN:-}
while [[ $# -gt 0 ]]; do
  case $1 in
    --root) root=$2; shift 2 ;;
    --bin) bin=$2; shift 2 ;;
    *) echo "usage: check.sh [--root DIR] [--bin CODE_INDEX]" >&2; exit 2 ;;
  esac
done
if [[ -z $bin ]]; then
  if command -v code-index >/dev/null; then bin=$(command -v code-index)
  elif [[ -x $repo/target/release/code-index ]]; then bin=$repo/target/release/code-index
  else
    echo "needs code-index on PATH, target/release/code-index, or CODE_INDEX_BIN" >&2
    exit 1
  fi
fi
command -v sqlite3 >/dev/null || { echo "needs sqlite3" >&2; exit 1; }
git -C "$root" rev-parse --is-inside-work-tree >/dev/null

bash "$here/build.sh"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

"$bin" --root "$root" --db "$work/index.sqlite" sync >/dev/null
"$here/check" index "$root" "$work/ref.sqlite" >/dev/null

sqlite3 -separator ' ' "$work/index.sqlite" \
  "SELECT 'file', path, hash FROM files ORDER BY path;
   SELECT 'chunk', f.path, c.start_line, c.end_line, c.hash
     FROM chunks c JOIN files f ON f.id = c.file
     ORDER BY f.path, c.start_line, c.end_line, c.hash;" >"$work/index.dump"
"$here/check" dump "$work/ref.sqlite" >"$work/ref.dump"

fail=0
if ! cmp -s "$work/index.dump" "$work/ref.dump"; then
  echo "file or chunk hashes differ" >&2
  diff -u "$work/index.dump" "$work/ref.dump" | head -40 >&2 || true
  fail=1
fi

for pattern in 'fn main' 'trigram_query' 'workspace_colgrep' 'fn'; do
  "$bin" --root "$root" --db "$work/index.sqlite" grep "$pattern" >"$work/index.grep"
  "$here/check" grep "$root" "$work/ref.sqlite" "$pattern" >"$work/ref.grep"
  if ! cmp -s "$work/index.grep" "$work/ref.grep"; then
    echo "grep lines differ for: $pattern" >&2
    diff -u "$work/index.grep" "$work/ref.grep" | head -20 >&2 || true
    fail=1
  fi
done

if [[ $fail -ne 0 ]]; then exit 1; fi
files=$(sqlite3 "$work/index.sqlite" "SELECT count(*) FROM files")
chunks=$(sqlite3 "$work/index.sqlite" "SELECT count(*) FROM chunks")
echo "matched $files files and $chunks chunks under $root"
