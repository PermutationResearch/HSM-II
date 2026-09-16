#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)"
# Reuse protected host binding resolution; no credentials enter ACP frames.
export HSM_COMPANY_DESKTOP_DISCOVER_ADAPTER=1
exec bash "$ROOT/scripts/company-os-mcp-server.sh" \
  "$ROOT/services/company-os-desktop-mcp-server/dist/mcp-server.js"
