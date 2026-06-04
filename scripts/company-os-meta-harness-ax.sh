#!/usr/bin/env bash
# Ax-only meta-harness experiment (demo signature — not for eval-pack company_* KPIs).
# For the normal profile use: bash scripts/company-os-harness.sh smoke|run
set -euo pipefail
REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
export HSM_META_HARNESS_EXECUTE=ax
export HSM_META_HARNESS_FORCE_WORKER=0
export HSM_CLAUDE_HARNESS=1
export HSM_CLAUDE_HARNESS_REQUIRED=1
case "${1:-up}" in
  up) exec "$REPO_ROOT/scripts/company-os-harness.sh" up ;;
  run|smoke)
    exec "$REPO_ROOT/scripts/company-os-harness.sh" "${1}" ;;
  *)
    echo "usage: $0 [up|run|smoke]  (Ax path — KPI pack needs company-os-harness.sh run)" >&2
    exit 1
    ;;
esac
