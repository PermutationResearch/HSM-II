#!/usr/bin/env bash
# Company OS owns consent; the local Zeron engine owns chat execution.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export HSM_COMPANY_OS_REMOTE_MCP_AUTH_MODE=company_os
# shellcheck source=scripts/company-os-outside-agents-config.sh
source "$ROOT/scripts/company-os-outside-agents-config.sh"
configure_company_os_outside_agents "$ROOT"
entry="$ROOT/services/company-os-mcp-server/dist/http-mcp-server.js"
if [[ ! -f "$ROOT/services/company-os-mcp-server/dist/outside-agent-server.js" ]]; then
  echo 'error: build the connector first: npm --prefix services/company-os-mcp-server run build' >&2
  exit 1
fi
desktop="${HSM_COMPANY_OS_OUTSIDE_AGENT_DESKTOP_EXECUTABLE:-company-os-desktop}"
if ! command -v "$desktop" >/dev/null 2>&1; then
  echo 'error: set HSM_COMPANY_OS_OUTSIDE_AGENT_DESKTOP_EXECUTABLE to the built Zeron executable and start that desktop engine.' >&2
  exit 1
fi
exec bash "$ROOT/scripts/company-os-mcp-server.sh" "$entry"
