#!/usr/bin/env bash
# Scoped Company OS PostgreSQL backup: canonical cluster role graph plus data.
#
# Compatibility surface only. The canonical role graph, the artifact safety
# invariants, and the process orchestration live in crates/company-os-db-cli;
# timeout, retry, idempotency, approval, and the receipt are enforced by the
# shared command runner from the registry.
#
# Usage:
#   bash scripts/company_os_backup.sh                       # timestamped default
#   bash scripts/company_os_backup.sh --output backup.sql
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
exec cargo run --quiet -p company-os-command-runner -- dispatch \
  --legacy-path scripts/company_os_backup.sh -- backup "$@"
