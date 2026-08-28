#!/usr/bin/env bash
# Dev-only console variant pointed at a locally built hsm_console on :3999
# (used to exercise routes the desktop-supervised :3847 binary predates).
export HSM_CONSOLE_URL="${HSM_CONSOLE_URL:-http://127.0.0.1:3999}"
exec "$(dirname "$0")/run-next-with-path.sh" "$@"
