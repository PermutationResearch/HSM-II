#!/usr/bin/env bash
# Type-check the COMMITTED tree (HEAD) in a throwaway worktree, sharing the
# dependency artifacts, so other sessions' dirty files cannot mask or cause
# a failure. Prints only the verdict.
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WT="${1:-/tmp/hsm-head-check}"
git -C "$ROOT" worktree add --detach "$WT" HEAD >/dev/null 2>&1 || { echo "worktree add failed" >&2; exit 1; }
( cd "$WT" && CARGO_TARGET_DIR="$ROOT/target" CARGO_PROFILE_DEV_DEBUG=0 cargo check --lib --features otlp-telemetry 2>&1 | grep -E "^error|Finished|could not compile|-->" | head -20 )
git -C "$ROOT" worktree remove --force "$WT" >/dev/null 2>&1 || true
