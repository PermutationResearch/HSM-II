#!/usr/bin/env bash
# Tern's Company OS chat attaches to Zeron's governed OMP harness.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
exec node "$ROOT/scripts/company-os-terminal.mjs" "$@"
