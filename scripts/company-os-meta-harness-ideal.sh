#!/usr/bin/env bash
# Deprecated name — use scripts/company-os-harness.sh (same canonical profile).
exec "$(cd "$(dirname "$0")/.." && pwd)/scripts/company-os-harness.sh" "$@"
