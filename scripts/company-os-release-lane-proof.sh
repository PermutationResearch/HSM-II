#!/usr/bin/env bash
# Run the destructive sacred-loop proof only against an explicitly isolated
# five-role database target.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

if [[ "${HSM_RELEASE_LANE_RUN:-0}" != "1" ]]; then
  echo "error: set HSM_RELEASE_LANE_RUN=1 to authorize the isolated release-lane proof" >&2
  exit 1
fi

node scripts/company-os-isolated-release-lane-contract.test.mjs
node scripts/company-os-release-digest.mjs --readiness-report-id release-lane-proof >/dev/null

# The recipe refuses the operating database and requires five distinct login
# principals before exporting the lane URLs used by the sacred-loop suite.
source config/company-os-isolated-release-lane.env

exec bash scripts/company-os-sacred-loops.sh
