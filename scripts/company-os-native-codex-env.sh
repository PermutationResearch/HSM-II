#!/usr/bin/env bash
# Configure the supported local Codex subscription execution lane.
# This file is sourced by company-os-up.sh and is independently testable.

if [[ "${HSM_EXECUTION_BACKEND:-}" != "codex" && -z "${HSM_DECISION_CODEX_MODEL:-}" ]]; then
  return 0 2>/dev/null || exit 0
fi

_company_os_codex_root="${ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}"
_company_os_node_bin="${HSM_VENDOR_CLI_SHIM_CMD:-}"
if [[ -z "$_company_os_node_bin" ]]; then
  _company_os_node_bin="$(type -P node 2>/dev/null || true)"
fi
if [[ "$_company_os_node_bin" != /* || ! -x "$_company_os_node_bin" ]]; then
  echo "error: HSM_EXECUTION_BACKEND=codex requires an absolute Node.js executable." >&2
  echo "  Install Node.js or set HSM_VENDOR_CLI_SHIM_CMD explicitly." >&2
  return 1 2>/dev/null || exit 1
fi

_company_os_codex_entry="${HSM_VENDOR_CLI_CODEX_BIN:-}"
if [[ -z "$_company_os_codex_entry" ]]; then
  _company_os_codex_entry="$(type -P codex 2>/dev/null || true)"
fi
if [[ "$_company_os_codex_entry" != /* ]]; then
  echo "error: HSM_EXECUTION_BACKEND=codex requires an absolute Codex CLI executable." >&2
  echo "  Install Codex CLI or set HSM_VENDOR_CLI_CODEX_BIN explicitly." >&2
  return 1 2>/dev/null || exit 1
fi
if ! _company_os_codex_bin="$("$_company_os_node_bin" "${_company_os_codex_root}/scripts/company-os-resolve-codex-bin.mjs" "$_company_os_codex_entry" 2>/dev/null)" \
  || [[ "$_company_os_codex_bin" != /* || ! -x "$_company_os_codex_bin" ]]; then
  echo "error: Codex native executable could not be resolved from $_company_os_codex_entry." >&2
  echo "  Set HSM_VENDOR_CLI_CODEX_BIN to the native Codex binary, not a script wrapper." >&2
  return 1 2>/dev/null || exit 1
fi

_company_os_codex_auth="${HSM_VENDOR_CLI_CODEX_AUTH_FILE:-}"
if [[ -z "$_company_os_codex_auth" ]]; then
  if [[ -n "${CODEX_HOME:-}" ]]; then
    _company_os_codex_auth="${CODEX_HOME}/auth.json"
  elif [[ -n "${HOME:-}" ]]; then
    _company_os_codex_auth="${HOME}/.codex/auth.json"
  else
    echo "error: HSM_EXECUTION_BACKEND=codex requires HSM_VENDOR_CLI_CODEX_AUTH_FILE or a home directory." >&2
    return 1 2>/dev/null || exit 1
  fi
fi

export HSM_VENDOR_CLI_CODEX_BIN="$_company_os_codex_bin"
export HSM_VENDOR_CLI_CODEX_AUTH_FILE="$_company_os_codex_auth"
if [[ "${HSM_EXECUTION_BACKEND:-}" != "codex" ]]; then
  unset _company_os_codex_root _company_os_node_bin _company_os_codex_entry _company_os_codex_bin _company_os_codex_auth
  return 0 2>/dev/null || exit 0
fi

export HSM_EXECUTE_WORKER_BACKEND="vendor_cli:codex"
export HSM_EXECUTOR=1
export HSM_OPERATOR_CLAUDE_CODE_MODE=0
export HSM_VENDOR_CLI_SHIM_CMD="$_company_os_node_bin"
export HSM_VENDOR_CLI_ARGS="${HSM_VENDOR_CLI_ARGS:-${_company_os_codex_root}/services/vendor-cli-shim/dist/index.js}"
export HSM_VENDOR_CLI_EXEC_ALLOWLIST="${HSM_VENDOR_CLI_EXEC_ALLOWLIST:-$_company_os_node_bin}"
export HSM_VENDOR_CLI_VERSION="${HSM_VENDOR_CLI_VERSION:-codex-local-v1}"
export HSM_EXECUTOR_MCP_COMMAND="${HSM_EXECUTOR_MCP_COMMAND:-$_company_os_node_bin}"
export HSM_EXECUTOR_MCP_SCRIPT="${HSM_EXECUTOR_MCP_SCRIPT:-${_company_os_codex_root}/services/executor/dist/mcp-server.js}"
export HSM_EXECUTOR_URL="${HSM_EXECUTOR_URL:-http://127.0.0.1:${HSM_EXECUTOR_PORT:-3849}}"

unset _company_os_codex_root _company_os_node_bin _company_os_codex_entry _company_os_codex_bin _company_os_codex_auth
