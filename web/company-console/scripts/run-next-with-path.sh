#!/usr/bin/env bash
# Turbopack's Rust worker pool spawns `node` by basename. Preview/sandbox environments
# often run with a minimal PATH where `node` is not found. Export a sane PATH *before*
# exec'ing Next so worker children inherit resolvable `node` (e.g. under /usr/local/bin).
#
# For `next dev`, pass `-H 127.0.0.1` (see package.json): otherwise Next may call
# `os.networkInterfaces()` to print the LAN URL and some environments throw
# (uv_interface_addresses / ERR_SYSTEM_ERROR).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
cd "$ROOT"

# Provider credentials are intentionally not loaded into the Next process.
# Set safe routing such as HSM_CONSOLE_URL in the process environment when
# needed; the authenticated Company OS API owns provider configuration.

_std_path="/usr/local/bin:/opt/homebrew/bin:/usr/bin:/bin"
export PATH="${_std_path}:${PATH:-}"

NEXT_CLI="$ROOT/node_modules/next/dist/bin/next"
if [[ ! -f "$NEXT_CLI" ]]; then
  echo "run-next-with-path.sh: missing $NEXT_CLI — run bun install --frozen-lockfile in web/company-console" >&2
  exit 1
fi

# Build the shared, pinned runtime before Next collects public release assets.
# Generated third-party bundles are artifacts; authored source remains linted.
case "${1:-}" in
  build|dev)
    # Bun includes dev dependencies unless --production is passed, so esbuild
    # remains available while preserving the caller's NODE_ENV for installers.
    bun --cwd "$ROOT/../../integrations/company-os-openui" install --frozen-lockfile
    bun --cwd "$ROOT/../../integrations/company-os-openui" run build
    ;;
esac
if [[ "${1:-}" == "dev" || "${1:-}" == "build" ]]; then
  node "$SCRIPT_DIR/setup-effectcraft.mjs"
fi

exec node "$NEXT_CLI" "$@"
