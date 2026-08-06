#!/usr/bin/env bash
# Quit Claude Desktop, wait until it is fully gone, then relaunch it attuned.
#
# Run this from Terminal.app — NEVER from inside a Claude session: quitting Claude ends
# that session, and the relaunch step would die with it. Electron only reads
# --remote-debugging-port at startup, and a launch while any instance is running hands the
# new process off to it and discards the flag, so the quit-and-wait must come first.
#
# Usage: scripts/attune-claude.sh [attunement-name]
set -euo pipefail
cd "$(dirname "$0")/.."

ATTUNEMENT="${1:-company-os-kanban}"
CLAUDE_BINARY="/Applications/Claude.app/Contents/MacOS/Claude"
# hsm-ii-control-plane; export your own HSM_COMPANY_ID to override.
export HSM_COMPANY_ID="${HSM_COMPANY_ID:-0af683d6-f3f5-486d-940b-b5836ca795dc}"

# pgrep -f cannot see this app's argv on macOS (hardened runtime); ps can.
claude_running() { ps -axo command= | grep -qF "$CLAUDE_BINARY"; }

if claude_running; then
  echo "Quitting Claude Desktop…"
  osascript -e 'tell application "Claude" to quit' || true
  for _ in $(seq 1 60); do
    claude_running || break
    sleep 1
  done
  if claude_running; then
    echo "Claude Desktop is still running — quit it manually, then re-run this script." >&2
    exit 1
  fi
fi

echo "Claude Desktop fully quit — relaunching attuned with \"$ATTUNEMENT\"…"
exec node dist/index.js run --host claude --attunement "$ATTUNEMENT" --launch
