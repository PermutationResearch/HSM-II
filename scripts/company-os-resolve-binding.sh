#!/usr/bin/env bash
set -euo pipefail

# Compatibility path only. Protected binding selection and validation live in
# the typed credentials adapter; the shared command runner owns the receipt.
ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT"
exec cargo run --quiet -p company-os-command-runner -- dispatch \
  --legacy-path scripts/company-os-resolve-binding.sh -- resolve-binding "$@"
