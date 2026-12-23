#!/usr/bin/env bash
# Launch the canonical Zeron desktop. Zeron itself owns the Company OS stack:
# it attaches to a healthy one or starts the source/packaged supervisor, then
# blocks the native window until the API is ready.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
HSM_CONSOLE_PORT="${HSM_CONSOLE_PORT:-3847}"
HSM_COMPANY_CONSOLE_PORT="${HSM_COMPANY_CONSOLE_PORT:-3050}"
API_BASE="${HSM_COMPANY_API_BASE:-${HSM_CONSOLE_URL:-http://127.0.0.1:${HSM_CONSOLE_PORT}}}"
WEB_BASE="${HSM_COMPANY_CONSOLE_URL:-http://127.0.0.1:${HSM_COMPANY_CONSOLE_PORT}}"
API_BASE="${API_BASE%/}"
WEB_BASE="${WEB_BASE%/}"
WORKSPACE_URL="${WEB_BASE}${HSM_AGENTCHAT_OPEN_PATH:-/workspace/start}"
API_HEALTH_URL="${API_BASE}/api/company/health"
WEB_HEALTH_URL="${WEB_BASE}/api/agent-chat-runtime"
WORKSPACE_HEALTH_URL="$WORKSPACE_URL"
WAIT_SECS="${HSM_COMPANY_OS_DESKTOP_WAIT_SECS:-30}"
DESKTOP_APPLICATIONS="${COMPANY_OS_USER_APPLICATIONS:-${HSMII_USER_APPLICATIONS:-${HOME:-}/Applications}}"
DESKTOP_APP="${HSM_COMPANY_OS_DESKTOP_APP:-$DESKTOP_APPLICATIONS/Company OS.app}"
SOURCE_TARGET_DIR="${HSM_COMPANY_OS_DESKTOP_TARGET_DIR:-$ROOT/target/company-os-desktop-launch}"
SOURCE_BINARY="${HSM_COMPANY_OS_DESKTOP_BINARY:-$SOURCE_TARGET_DIR/debug/company-os-desktop}"
SOURCE_RUNTIME_BINARY="$SOURCE_TARGET_DIR/debug/hsm_console"
SOURCE_INSTALLER="${HSM_COMPANY_OS_DESKTOP_SOURCE_INSTALLER:-$ROOT/scripts/install-company-os-desktop-app.sh}"
DESKTOP_LOG="${HSM_COMPANY_OS_DESKTOP_LOG:-${TMPDIR:-/tmp}/company-os-desktop.log}"
READY_URL="$WORKSPACE_URL"
NO_OPEN=0

usage() {
  cat <<'EOF'
Company OS Desktop

Usage:
  company-os desktop
  company-os desktop --status
  company-os desktop --no-open  # open Zeron without opening the browser

Starts or reuses the local runtime, waits for the API and Workspace page,
then opens both the canonical Zeron desktop and the ready Workspace URL.
The command daemonizes the app and prints one URL; quit the app normally and
use `company-os down` to stop checkout-owned local services.
EOF
}

fail() {
  printf 'company-os failed: %s\nlog: %s\n' "$1" "$DESKTOP_LOG" >&2
  exit 1
}

http_ok() {
  curl -sfS -m 2 "$1" >/dev/null 2>&1
}

api_ready() {
  http_ok "$API_HEALTH_URL"
}

workspace_ready() {
  http_ok "$WEB_HEALTH_URL" && http_ok "$WORKSPACE_HEALTH_URL"
}

wait_for_workspace() {
  local attempt
  for attempt in $(seq 1 "$WAIT_SECS"); do
    if api_ready && { [[ "$NO_OPEN" == "1" ]] || workspace_ready; }; then
      if [[ "$NO_OPEN" == "1" ]]; then
        READY_URL="$API_HEALTH_URL"
      fi
      return 0
    fi
    sleep 1
  done
  if ! api_ready; then
    fail "the Company OS API did not become ready within ${WAIT_SECS}s"
  fi
  fail "the Company Console workspace did not become ready at ${WORKSPACE_URL} within ${WAIT_SECS}s"
}

open_workspace() {
  if [[ "$NO_OPEN" == "1" ]]; then
    return 0
  fi
  command -v open >/dev/null 2>&1 || fail 'could not open the Workspace URL: macOS `open` is unavailable'
  open "$WORKSPACE_URL" >>"$DESKTOP_LOG" 2>&1 \
    || fail "the Workspace is ready but its URL could not be opened: ${WORKSPACE_URL}"
}

launch_installed_app() {
  [[ -x "$DESKTOP_APP/Contents/MacOS/company-os-desktop" ]] || return 1
  if command -v open >/dev/null 2>&1; then
    if open "$DESKTOP_APP" >>"$DESKTOP_LOG" 2>&1; then
      return 0
    fi
    # Launch Services can reject a valid bundle even when its signed native
    # executable is present. Keep startup recoverable by launching Zeron
    # directly with the same checkout/readiness context.
    printf 'company-os: Launch Services could not open the app bundle; starting its executable directly.\n' >>"$DESKTOP_LOG"
  fi
  HSMII_HOME="$ROOT" HSM_AGENTCHAT_WAIT_SECS="$WAIT_SECS" \
    "$DESKTOP_APP/Contents/MacOS/company-os-desktop" >>"$DESKTOP_LOG" 2>&1 &
}

build_source_artifacts() {
  if [[ ! -x "$SOURCE_BINARY" || ! -x "$SOURCE_RUNTIME_BINARY" ]]; then
    command -v cargo >/dev/null 2>&1 \
      || fail 'Zeron is not installed and the source build tool is unavailable'
    (
      cd "$ROOT"
      RUSTC_WRAPPER= RUSTC_WORKSPACE_WRAPPER= \
        CARGO_TARGET_DIR="$SOURCE_TARGET_DIR" cargo build --locked --bin hsm_console --features otlp-telemetry
      # Run from the desktop workspace so rustup observes its pinned GPUI
      # toolchain instead of silently using the repository's default Rust.
      cd "$ROOT/external/company-os-desktop"
      RUSTC_WRAPPER= RUSTC_WORKSPACE_WRAPPER= CARGO_TARGET_DIR="$SOURCE_TARGET_DIR" \
        cargo build --locked --package company-os-desktop
    ) >>"$DESKTOP_LOG" 2>&1 || fail 'the Zeron desktop could not be built'
  fi
}

source_desktop_supported() {
  [[ "${HSM_COMPANY_OS_DESKTOP_ALLOW_UNSUPPORTED_PLATFORM:-0}" == "1" ]] && return 0
  [[ "$(uname -s)" == "Darwin" && "$(uname -m)" == "arm64" ]]
}

install_source_app() {
  # A source build is still launched as a real macOS app bundle. That retains
  # Zeron's bundle identity, its hsmii-home pointer, bundled RTK, and the
  # verified hsm_console runtime instead of treating a raw development binary
  # as the customer-facing desktop.
  COMPANY_OS_DESKTOP_BINARY="$SOURCE_BINARY" \
    COMPANY_OS_CONSOLE_BINARY="$SOURCE_RUNTIME_BINARY" \
    COMPANY_OS_USER_APPLICATIONS="$DESKTOP_APPLICATIONS" \
    bash "$SOURCE_INSTALLER" >>"$DESKTOP_LOG" 2>&1 \
    || fail 'the source Zeron app could not be installed'
  DESKTOP_APP="$DESKTOP_APPLICATIONS/Company OS.app"
}

launch_source_app() {
  source_desktop_supported \
    || fail 'the source Zeron preview requires macOS on Apple silicon'
  build_source_artifacts
  install_source_app
  launch_installed_app || fail 'the source Zeron app was installed but could not be opened'
}

mkdir -p "$(dirname "$DESKTOP_LOG")" || {
  printf 'company-os failed: could not create the desktop log directory\nlog: %s\n' "$DESKTOP_LOG" >&2
  exit 1
}

case "${1:-}" in
  -h|--help|help)
    usage
    exit 0
    ;;
  --status)
    if api_ready && workspace_ready; then
      printf 'company-os: %s\n' "$READY_URL"
      exit 0
    fi
    fail "the desktop workspace is not ready at ${WORKSPACE_URL}"
    ;;
  --no-open)
    # Keep Zeron as the product entry point while allowing scripted callers
    # to suppress the browser window.
    NO_OPEN=1
    ;;
  '')
    ;;
  *)
    fail "unknown desktop option $1"
    ;;
esac

if ! launch_installed_app; then
  launch_source_app
fi
wait_for_workspace
open_workspace
printf 'company-os: %s\n' "$READY_URL"
