#!/usr/bin/env bash
# A sandbox may inspect the queue without permission to signal its owner.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/hsm-build-queue-permission.XXXXXX")"
trap 'rm -rf "$TMP_DIR"' EXIT
mkdir -p "$TMP_DIR/tickets"
ticket="000000000001-000000000001"
printf '%s\n' "$$" "" "$(date +%s)" "$ROOT" 'cargo check --lib' > "$TMP_DIR/tickets/$ticket"
ln -s "$ticket" "$TMP_DIR/slot"
status="$(
  kill() { printf '%s\n' 'kill: Operation not permitted' >&2; return 1; }
  export -f kill
  HSM_BUILD_QUEUE_DIR="$TMP_DIR" bash "$ROOT/scripts/build-queue.sh" status
)"
[[ "$status" == *'building '* ]] || { echo "permission denied must preserve the build owner: $status" >&2; exit 1; }
[[ -f "$TMP_DIR/tickets/$ticket" ]] || { echo 'status removed an owner it could not inspect' >&2; exit 1; }
echo 'build-queue permission regression passed'
