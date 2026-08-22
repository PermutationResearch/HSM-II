#!/usr/bin/env bash
# Regenerates the edit-format differential in docs/EDIT_FORMAT_BENCHMARK.md.
#
#   bash scripts/hashline-edit-format-benchmark.sh [--out PATH]
#
# Writes the raw measured tables. The published document wraps them in
# methodology and limitations, so update its numbers from this output rather
# than overwriting it.
#
# Builds into its own target directory: this repo's workspace lock is regularly
# held by a long root-crate build, and hsm-hashline has three dependencies —
# isolating it turns a queued wait into a few seconds.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$ROOT/target/hashline-edit-format-benchmark.md"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --out) OUT="${2:?missing value for --out}"; shift 2 ;;
    -h|--help) sed -n '2,9p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 1 ;;
  esac
done

TARGET_DIR="${HSM_HASHLINE_BENCH_TARGET_DIR:-${TMPDIR:-/tmp}/hsm-hashline-bench-target}"
mkdir -p "$(dirname "$OUT")"

cd "$ROOT"
HSM_HASHLINE_BENCH_OUT="$OUT" \
CARGO_TARGET_DIR="$TARGET_DIR" \
CARGO_INCREMENTAL=0 \
  cargo test -p hsm-hashline --test edit_format_differential -- --nocapture

echo
echo "measured tables: $OUT"
echo "published document: docs/EDIT_FORMAT_BENCHMARK.md"
