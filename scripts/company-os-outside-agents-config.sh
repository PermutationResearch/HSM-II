#!/usr/bin/env bash
# Source this helper before starting the API and bridge. Never exports tokens.
configure_company_os_outside_agents() {
  local task_repo_root="$1"
  local task_binding task_mode task_company_id="" task_key task_value
  task_binding="$(bash "$task_repo_root/scripts/company-os-resolve-binding.sh")" || return
  if [[ ! -f "$task_binding" || -L "$task_binding" ]]; then
    echo 'error: outside agents require the canonical private Company OS company binding.' >&2
    return 1
  fi
  task_mode="$(stat -f '%Lp' "$task_binding" 2>/dev/null || stat -c '%a' "$task_binding")"
  if [[ "$task_mode" != "600" ]]; then
    echo 'error: outside-agent company binding must have mode 600.' >&2
    return 1
  fi
  while IFS='=' read -r task_key task_value; do
    if [[ "$task_key" == "HSM_COMPANY_ID" ]]; then task_company_id="$task_value"; fi
  done <"$task_binding"
  if [[ ! "$task_company_id" =~ ^[0-9a-fA-F-]{36}$ ]] \
    || [[ -n "${HSM_COMPANY_OS_REMOTE_MCP_COMPANY_ID:-}" && "$HSM_COMPANY_OS_REMOTE_MCP_COMPANY_ID" != "$task_company_id" ]]; then
    echo 'error: outside-agent resource company must match the canonical bridge binding.' >&2
    return 1
  fi
  export HSM_COMPANY_OS_REMOTE_MCP_COMPANY_ID="$task_company_id"
  export HSM_COMPANY_OS_REMOTE_MCP_RESOURCE="${HSM_COMPANY_OS_REMOTE_MCP_RESOURCE:-http://127.0.0.1:3853/mcp}"
  export HSM_COMPANY_OS_CONSOLE_ORIGIN="${HSM_COMPANY_OS_CONSOLE_ORIGIN:-http://127.0.0.1:${HSM_COMPANY_CONSOLE_PORT:-3050}}"
}
