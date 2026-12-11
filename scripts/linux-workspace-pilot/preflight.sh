#!/usr/bin/env bash
# Read-only probes; the only write is a new explicitly named evidence file.
set -euo pipefail
script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
exec python3 "$script_dir/preflight.py" "$@"
