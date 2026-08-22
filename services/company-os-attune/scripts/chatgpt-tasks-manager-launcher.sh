#!/usr/bin/env bash
# Dock/login entrypoint for ChatGPT + Tasks Manager.
# - Running ChatGPT with CDP: focus it and exit.
# - Running ChatGPT without CDP: explain why Tasks Manager cannot attach and
#   require an explicit user choice before any relaunch.
# - Closed ChatGPT: ensure the attach-only supervisor exists, then launch the
#   signed host app with loopback CDP. Never quits or kills the host.
set -euo pipefail

ATTUNE_ROOT="${HSM_ATTUNE_ROOT:-/Users/cno/hyper-stigmergic-morphogenesisII/services/company-os-attune}"
LOG_FILE="${HSM_ATTUNE_LOG_FILE:-/private/tmp/codex-attune.log}"
OPEN_BINARY="${HSM_OPEN_BINARY:-/usr/bin/open}"
DIALOG_BINARY="${HSM_DIALOG_BINARY:-/usr/bin/osascript}"
CODEX_APP_BUNDLE_ID="${HSM_CODEX_APP_BUNDLE_ID:-com.openai.codex}"
PORT_FILE="${HSM_CODEX_CDP_PORT_FILE:-/private/tmp/codex-attune.port}"
SUPERVISOR_SCRIPT="$ATTUNE_ROOT/scripts/codex-kanban-supervisor.sh"
ATTUNE_LAUNCHER="$ATTUNE_ROOT/scripts/attune-codex.sh"

CODEX_BINARY="${HSM_CODEX_BINARY:-}"
if [[ -z "$CODEX_BINARY" ]]; then
  for candidate in \
    "/Applications/Codex.app/Contents/MacOS/Codex" \
    "/Applications/ChatGPT.app/Contents/MacOS/ChatGPT" \
    "$HOME/Applications/Codex.app/Contents/MacOS/Codex" \
    "$HOME/Applications/ChatGPT.app/Contents/MacOS/ChatGPT"; do
    if [[ -x "$candidate" ]]; then
      CODEX_BINARY="$candidate"
      break
    fi
  done
fi

if [[ -z "$CODEX_BINARY" || ! -x "$CODEX_BINARY" ]]; then
  printf 'ChatGPT/Codex executable not found; no app was changed.\n' >>"$LOG_FILE"
  exit 1
fi

codex_main_pid() {
  local pid command
  while read -r pid command; do
    [[ "$pid" =~ ^[0-9]+$ ]] || continue
    if [[ "$command" == "$CODEX_BINARY" || "$command" == "$CODEX_BINARY "* ]]; then
      printf '%s\n' "$pid"
      return 0
    fi
  done < <(ps -axo pid=,command=)
  return 1
}

supervisor_running() {
  local pid command
  while read -r pid command; do
    [[ "$pid" =~ ^[0-9]+$ ]] || continue
    if [[ "$command" == "$SUPERVISOR_SCRIPT" ||
          "$command" == "$SUPERVISOR_SCRIPT "* ||
          "$command" == "/bin/bash $SUPERVISOR_SCRIPT" ||
          "$command" == "bash $SUPERVISOR_SCRIPT" ]]; then
      return 0
    fi
  done < <(ps -axo pid=,command=)
  return 1
}

cdp_ready() {
  [[ -s "$PORT_FILE" ]] || return 1
  local port response
  port="$(tr -d '\n' <"$PORT_FILE")"
  [[ "$port" =~ ^[0-9]+$ ]] || return 1
  response="$(/usr/bin/curl --silent --fail --max-time 1 \
    "http://127.0.0.1:$port/json/list" 2>/dev/null)" || return 1
  [[ "$response" == *"app://-/index.html"* ]]
}

if codex_main_pid >/dev/null; then
  if ! cdp_ready; then
    if ! "$DIALOG_BINARY" -e \
      'display dialog "ChatGPT is already open without Tasks Manager support. Activating Tasks Manager requires ChatGPT to quit once and reopen through this launcher." buttons {"Keep ChatGPT Open", "Restart with Tasks Manager"} default button "Restart with Tasks Manager" cancel button "Keep ChatGPT Open" with title "ChatGPT Tasks Manager" with icon caution'; then
      exec "$OPEN_BINARY" -b "$CODEX_APP_BUNDLE_ID"
    fi

    if [[ ! -x "$SUPERVISOR_SCRIPT" || ! -x "$ATTUNE_LAUNCHER" ]]; then
      "$DIALOG_BINARY" -e \
        'display alert "Tasks Manager files are unavailable" message "ChatGPT was left open. Restore the Tasks Manager installation before trying again." as critical' || true
      exec "$OPEN_BINARY" -b "$CODEX_APP_BUNDLE_ID"
    fi

    # attune-codex resolves Node, tsx, esbuild, the attunement, and the signed
    # host binary before it checks the running process. Exit 2 therefore proves
    # the relaunch dependencies are ready without changing the current app.
    preflight_status=0
    HSM_ATTUNE_LAUNCH_ONLY=1 "$ATTUNE_LAUNCHER" codex-thread-kanban \
      >>"$LOG_FILE" 2>&1 || preflight_status="$?"
    if [[ "$preflight_status" != "2" ]]; then
      "$DIALOG_BINARY" -e \
        'display alert "Tasks Manager could not prepare ChatGPT" message "ChatGPT was left open. Check /private/tmp/codex-attune.log for the exact launcher error." as critical' || true
      exec "$OPEN_BINARY" -b "$CODEX_APP_BUNDLE_ID"
    fi

    if ! "$DIALOG_BINARY" -e 'tell application id "com.openai.codex" to quit'; then
      printf 'Tasks Manager restart was confirmed, but ChatGPT refused the quit request.\n' >>"$LOG_FILE"
      exec "$OPEN_BINARY" -b "$CODEX_APP_BUNDLE_ID"
    fi
    for _ in $(seq 1 100); do
      if ! codex_main_pid >/dev/null; then
        break
      fi
      sleep 0.1
    done
    if codex_main_pid >/dev/null; then
      "$DIALOG_BINARY" -e \
        'display alert "ChatGPT is still busy" message "Tasks Manager did not force-quit it. Finish the active work, quit ChatGPT normally, then click this launcher again." as critical' || true
      exec "$OPEN_BINARY" -b "$CODEX_APP_BUNDLE_ID"
    fi
  fi
  if codex_main_pid >/dev/null; then
    exec "$OPEN_BINARY" -b "$CODEX_APP_BUNDLE_ID"
  fi
fi

if [[ ! -x "$SUPERVISOR_SCRIPT" || ! -x "$ATTUNE_LAUNCHER" ]]; then
  printf 'Tasks Manager launcher files are unavailable under %s; ChatGPT was not launched.\n' \
    "$ATTUNE_ROOT" >>"$LOG_FILE"
  exit 1
fi

if ! supervisor_running; then
  HSM_ATTUNE_LOG_FILE="$LOG_FILE" \
    /usr/bin/nohup /bin/bash "$SUPERVISOR_SCRIPT" >>"$LOG_FILE" 2>&1 </dev/null &
fi

HSM_ATTUNE_LAUNCH_ONLY=1 exec "$ATTUNE_LAUNCHER" codex-thread-kanban
