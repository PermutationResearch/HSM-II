#!/usr/bin/env bash
# One command: start Research Chat on this machine and print its address.
#
# Usage (from anywhere in the checkout):
#   bash scripts/research-chat-up.sh [--port N]
#
# Env (optional):
#   RESEARCH_WORKSPACE_PORT — port to listen on (default 4319; --port wins)
#   MARKET_DESK_HOME        — where Research Chat keeps its data (default ~/.market-desk)
#
# It checks for Node 24 or newer, installs the chat's packages on the first run (and again when their lockfile
# changes), refuses a port that is already taken, then runs the desk server in the foreground. Ctrl-C stops it.
# Guide: web/research/README.md
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
desk="$repo/web/market-desk"
runtime="$repo/web/research/core/json-runtime"
port="${RESEARCH_WORKSPACE_PORT:-4319}"

usage() { echo "Usage: bash scripts/research-chat-up.sh [--port N]   (or set RESEARCH_WORKSPACE_PORT)"; }
while [ $# -gt 0 ]; do
  case "$1" in
    --port) [ $# -ge 2 ] || { usage >&2; exit 2; }; port="$2"; shift 2 ;;
    --port=*) port="${1#--port=}"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done
if ! [[ "$port" =~ ^[0-9]+$ ]] || [ "$port" -lt 1 ] || [ "$port" -gt 65535 ]; then
  echo "The port must be a number from 1 to 65535 (got '$port')." >&2; exit 2
fi

if ! command -v node >/dev/null 2>&1; then
  echo "Research Chat needs Node 24 or newer, and no 'node' was found. Install it from https://nodejs.org" >&2; exit 1
fi
version="$(node -p 'process.versions.node')"
if [ "${version%%.*}" -lt 24 ]; then
  echo "Research Chat needs Node 24 or newer; this machine has $version. Install a newer one from https://nodejs.org" >&2; exit 1
fi

# npm records what it installed in node_modules/.package-lock.json; a newer lockfile means the packages changed.
if [ ! -f "$runtime/node_modules/.package-lock.json" ] || [ "$runtime/package-lock.json" -nt "$runtime/node_modules/.package-lock.json" ]; then
  echo "Installing Research Chat's packages (first run only)..."
  (cd "$runtime" && npm ci --no-audit --no-fund --loglevel=error)
fi

if ! node -e 'const s=require("net").createServer();s.once("error",()=>process.exit(1));s.listen(+process.argv[1],"127.0.0.1",()=>s.close())' "$port"; then
  echo "Port $port is already in use (Research Chat may already be running there). Pick another: --port <number>" >&2; exit 1
fi

echo "Starting Research Chat on port $port. Press Ctrl-C to stop it."
cd "$desk"
RESEARCH_WORKSPACE_PORT="$port" exec node research/local-workspace-server.mjs
