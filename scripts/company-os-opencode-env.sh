# shellcheck shell=bash
# Sourced after the chat preset by company-os-up.sh. Keep existing chat and
# worker defaults. Only explicitly bound OpenCode requests use this CLI.
_opencode_bin="${HSM_VENDOR_CLI_OPENCODE_BIN:-$(command -v opencode-v2 || command -v opencode || true)}"
_opencode_node="${HSM_VENDOR_CLI_SHIM_CMD:-$(command -v node || true)}"
if [[ "$_opencode_bin" != /* || ! -x "$_opencode_bin" || "$_opencode_node" != /* || ! -x "$_opencode_node" ]]; then
  echo "OpenCode workers require absolute executable paths for OpenCode v2 and node." >&2
  return 1
fi
if ! _opencode_version="$("$_opencode_bin" --version)" || [[ ! "$_opencode_version" =~ ^(opencode[[:space:]]+)?v?2\. ]]; then
  echo "HSM_OPENCODE_FREE requires OpenCode v2. Set HSM_VENDOR_CLI_OPENCODE_BIN to its absolute executable path." >&2
  return 1
fi
# With no explicit order the client derives its chain from provider keys.
# Appending here would replace that chain with OpenCode alone.
if [[ -z "${HSM_LLM_PROVIDER_ORDER:-}" ]]; then
  echo "HSM_OPENCODE_FREE=1 requires an explicit HSM_LLM_PROVIDER_ORDER to extend." >&2
  return 1
fi
export HSM_VENDOR_CLI_OPENCODE_BIN="$_opencode_bin"
# A dedicated HSM login is opt-in. Never inherit a personal OpenCode store.
if [[ -d "$HOME/.hsmii/opencode-v2" ]]; then
  export HSM_OPENCODE_DATA_HOME="${HSM_OPENCODE_DATA_HOME:-$HOME/.hsmii/opencode-v2/.local/share}"
fi
export HSM_VENDOR_CLI_SHIM_CMD="$_opencode_node"
export HSM_VENDOR_CLI_ARGS="${HSM_VENDOR_CLI_ARGS:-$ROOT/services/vendor-cli-shim/dist/index.js}"
export HSM_VENDOR_CLI_EXEC_ALLOWLIST="${HSM_VENDOR_CLI_EXEC_ALLOWLIST:-$_opencode_node}"
export HSM_EXECUTOR=1
export HSM_EXECUTOR_MCP_COMMAND="${HSM_EXECUTOR_MCP_COMMAND:-$_opencode_node}"
export HSM_EXECUTOR_MCP_SCRIPT="${HSM_EXECUTOR_MCP_SCRIPT:-$ROOT/services/executor/dist/mcp-server.js}"
case ",$HSM_LLM_PROVIDER_ORDER," in
  *,opencode,*) ;;
  *) export HSM_LLM_PROVIDER_ORDER="$HSM_LLM_PROVIDER_ORDER,opencode" ;;
esac
unset _opencode_bin _opencode_node _opencode_version
