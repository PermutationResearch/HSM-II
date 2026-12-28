#!/usr/bin/env bash
# Only this integration test needs its own role-separated PostgreSQL cluster.
set -euo pipefail
if [[ ${1##*/} =~ ^governed_analytics_http-[0-9a-f]+$ ]]; then
  exec node "$(dirname "$0")/ci-rust-governed.mjs" "$@"
fi
exec "$@"
