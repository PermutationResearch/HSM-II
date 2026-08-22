#!/usr/bin/env bash
# Safe launch-only Terminal entry point. It starts a CDP-enabled Codex when the
# app is closed and refuses without disturbing it when the app is already open.
set -euo pipefail
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
exec "$SCRIPT_DIR/attune-codex.sh" codex-thread-kanban
