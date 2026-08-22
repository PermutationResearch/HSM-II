#!/usr/bin/env bash
# Background helper for Tasks Manager. It only attaches to an already-live
# loopback CDP endpoint. It never quits, kills, launches, or relaunches Codex.
set -u

cd "$(dirname "$0")/.." || exit 1

ATTACH_RETRY_SECONDS="${HSM_CODEX_ATTACH_RETRY_SECONDS:-5}"
PORT_FILE="${HSM_CODEX_CDP_PORT_FILE:-/private/tmp/codex-attune.port}"
LOG_FILE="${HSM_CODEX_ATTUNE_LOG_FILE:-/private/tmp/codex-attune.log}"
CODEX_BINARY=""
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
[[ -n "$CODEX_BINARY" ]] || exit 1

NODE_BINARY="${HSM_ATTUNE_NODE_BINARY:-}"
if [[ -z "$NODE_BINARY" ]]; then
  for candidate in "$(command -v node 2>/dev/null || true)" /opt/homebrew/bin/node /usr/local/bin/node; do
    if [[ -n "$candidate" && -x "$candidate" ]]; then
      NODE_BINARY="$candidate"
      break
    fi
  done
fi
[[ -n "$NODE_BINARY" ]] || exit 1
export PATH="$(dirname "$NODE_BINARY"):/usr/bin:/bin:/usr/sbin:/sbin"
if [[ -z "${ESBUILD_BINARY_PATH:-}" ]]; then
  NODE_ARCH="$($NODE_BINARY -p 'process.arch')"
  for candidate in \
    "$PWD/node_modules/@esbuild/darwin-$NODE_ARCH/bin/esbuild" \
    "$PWD/node_modules/@esbuild/darwin-arm64/bin/esbuild" \
    "$PWD/node_modules/@esbuild/darwin-x64/bin/esbuild"; do
    if [[ -x "$candidate" ]]; then
      export ESBUILD_BINARY_PATH="$candidate"
      break
    fi
  done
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

cdp_ready() {
  [[ -s "$PORT_FILE" ]] || return 1
  local port
  port="$(tr -d '\n' <"$PORT_FILE")"
  [[ "$port" =~ ^[0-9]+$ ]] || return 1
  "$NODE_BINARY" -e '
    const port = process.argv[1];
    fetch(`http://127.0.0.1:${port}/json/list`)
      .then((response) => response.json())
      .then((targets) => process.exit(targets.some((target) =>
        target.type === "page" && target.url === "app://-/index.html") ? 0 : 1))
      .catch(() => process.exit(1));
  ' "$port" >/dev/null 2>&1
}

last_attach_at=0
reported_missing_cdp_pid=""
sidecar_pid=""

while true; do
  current_pid="$(codex_main_pid || true)"
  if [[ -z "$current_pid" ]]; then
    reported_missing_cdp_pid=""
    if [[ -n "$sidecar_pid" ]] && kill -0 "$sidecar_pid" 2>/dev/null; then
      kill "$sidecar_pid" 2>/dev/null || true
    fi
    sidecar_pid=""
    sleep 2
    continue
  fi

  if cdp_ready; then
    reported_missing_cdp_pid=""
    if [[ -n "$sidecar_pid" ]] && kill -0 "$sidecar_pid" 2>/dev/null; then
      sleep 2
      continue
    fi
    sidecar_pid=""
    now="$(date +%s)"
    if (( now - last_attach_at >= ATTACH_RETRY_SECONDS )); then
      last_attach_at="$now"
      port="$(tr -d '\n' <"$PORT_FILE")"
      printf '[%s] attaching Tasks Manager sidecar to Codex pid %s on port %s\n' \
        "$(date -u +%FT%TZ)" "$current_pid" "$port" >>"$LOG_FILE"
      "$NODE_BINARY" --import tsx/esm src/index.ts run \
        --port "$port" \
        --attunement codex-thread-kanban \
        >>"$LOG_FILE" 2>&1 &
      sidecar_pid="$!"
    fi
    sleep 2
    continue
  fi

  if [[ -n "$sidecar_pid" ]] && kill -0 "$sidecar_pid" 2>/dev/null; then
    kill "$sidecar_pid" 2>/dev/null || true
  fi
  sidecar_pid=""

  if [[ "$current_pid" != "$reported_missing_cdp_pid" ]]; then
    reported_missing_cdp_pid="$current_pid"
    printf '[%s] Codex pid %s has no live loopback CDP endpoint; leaving the app untouched. Tasks Manager will attach only to a future CDP-enabled launch.\n' \
      "$(date -u +%FT%TZ)" "$current_pid" >>"$LOG_FILE"
  fi
  sleep 2
done
