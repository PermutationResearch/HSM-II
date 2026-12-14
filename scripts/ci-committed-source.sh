#!/usr/bin/env bash
# Development consoles embed the source migrations directory. Recreate that
# exact absolute path on the startup runner, refusing any existing directory.
set -euo pipefail
[[ "${GITHUB_RUN_ID:-}" =~ ^[0-9]+$ && "${GITHUB_RUN_ATTEMPT:-}" =~ ^[0-9]+$ ]] || exit 2
directory="/tmp/hsm-committed-$GITHUB_RUN_ID-$GITHUB_RUN_ATTEMPT"
mkdir -m 700 "$directory"
printf '%s\n' "$directory"
