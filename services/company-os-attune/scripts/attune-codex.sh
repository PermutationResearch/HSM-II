#!/usr/bin/env bash
# Launch Codex Desktop with a loopback-only CDP endpoint and inject the
# requested attunement. If Codex is already running, leave it untouched.
#
# The macOS Codex bundle is currently distributed as ChatGPT.app on some
# installations (bundle id com.openai.codex), while older installations use
# Codex.app. The TypeScript host registry and this wrapper recognize both.
#
# This is deliberately launch-only. Adding a CDP endpoint to an existing
# Electron process is not supported, so a running app is never quit or killed
# to manufacture one.
#
# Usage: scripts/attune-codex.sh [attunement-name] [additional run flags]
set -euo pipefail
cd "$(dirname "$0")/.."

ATTUNEMENT="${1:-codex-thread-kanban}"
if [[ $# -gt 0 ]]; then
  shift
fi

# Resolve every dependency before launching the app. Login items inherit a
# minimal macOS PATH, so also check the standard Homebrew installation paths.
NODE_BINARY="${HSM_ATTUNE_NODE_BINARY:-}"
if [[ -z "$NODE_BINARY" ]]; then
  for candidate in \
    "$(command -v node 2>/dev/null || true)" \
    "/opt/homebrew/bin/node" \
    "/usr/local/bin/node"; do
    if [[ -n "$candidate" && -x "$candidate" ]]; then
      NODE_BINARY="$candidate"
      break
    fi
  done
fi
if [[ -z "$NODE_BINARY" || ! -x "$NODE_BINARY" ]]; then
  echo "Codex Attune needs Node.js; ChatGPT was not changed." >&2
  exit 1
fi
export PATH="$(dirname "$NODE_BINARY"):/usr/bin:/bin:/usr/sbin:/sbin"
# A universal Node launched from a translated app can spawn child processes in
# the shell architecture even when the installed esbuild binary is native arm64.
# Pin the package's verified binary before the tsx preflight in that case.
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
if [[ ! -d "attunements/$ATTUNEMENT" && ! -d "$ATTUNEMENT" ]]; then
  echo "Attunement \"$ATTUNEMENT\" does not exist; Codex was not changed." >&2
  exit 1
fi
if ! "$NODE_BINARY" --import tsx/esm -e 'process.exit(0)'; then
  echo "The Attune TypeScript runtime is unavailable; Codex was not changed." >&2
  exit 1
fi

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

if [[ -z "$CODEX_BINARY" ]]; then
  echo "Codex was not found as Codex.app or ChatGPT.app in /Applications or ~/Applications." >&2
  exit 1
fi

# pgrep cannot reliably inspect hardened macOS app argv; ps can. Read the full
# stream instead of using `grep -q`: with pipefail, grep's early exit makes ps
# receive SIGPIPE and turns a successful match into a false negative.
codex_running() {
  [[ -n "$(codex_pids)" ]]
}

codex_pids() {
  local pid command
  while read -r pid command; do
    [[ "$pid" =~ ^[0-9]+$ ]] || continue
    if [[ "$command" == "$CODEX_BINARY" || "$command" == "$CODEX_BINARY "* ]]; then
      printf '%s\n' "$pid"
    fi
  done < <(ps -axo pid=,command=)
}

if codex_running; then
  echo "Codex Desktop is already running; leaving the app untouched." >&2
  echo "Tasks Manager can attach only when Codex was started with a loopback CDP endpoint." >&2
  exit 2
fi

echo "Launching Codex Desktop with a loopback CDP endpoint and \"$ATTUNEMENT\"…"
CDP_PORT="$("$NODE_BINARY" -e 'const net = require("node:net"); const server = net.createServer(); server.listen(0, "127.0.0.1", () => { console.log(server.address().port); server.close(); });')"
CDP_PORT_FILE="${HSM_CODEX_CDP_PORT_FILE:-/private/tmp/codex-attune.port}"

echo "warning: Codex will expose an unauthenticated DevTools endpoint on 127.0.0.1:$CDP_PORT."
echo "         It remains available to other processes running as this user until Codex quits."
"$CODEX_BINARY" \
  "--remote-debugging-port=$CDP_PORT" \
  "--remote-debugging-address=127.0.0.1" \
  >/dev/null 2>&1 &

cdp_ready=false
for _ in $(seq 1 100); do
  if "$NODE_BINARY" -e '
    const port = process.argv[1];
    fetch(`http://127.0.0.1:${port}/json/list`)
      .then((response) => response.json())
      .then((targets) => process.exit(targets.some((target) =>
        target.type === "page" && target.url === "app://-/index.html") ? 0 : 1))
      .catch(() => process.exit(1));
  ' "$CDP_PORT"; then
    cdp_ready=true
    break
  fi
  sleep 0.1
done
if [[ "$cdp_ready" != true ]]; then
  echo "Codex started, but its main CDP page did not appear on 127.0.0.1:$CDP_PORT." >&2
  exit 1
fi

printf '%s\n' "$CDP_PORT" >"$CDP_PORT_FILE"
if [[ "${HSM_ATTUNE_LAUNCH_ONLY:-0}" == "1" ]]; then
  echo "Codex CDP is ready on 127.0.0.1:$CDP_PORT — the Tasks Manager supervisor will attach."
  exit 0
fi
echo "Codex CDP is ready on 127.0.0.1:$CDP_PORT — injecting \"$ATTUNEMENT\"…"
exec "$NODE_BINARY" --import tsx/esm src/index.ts run \
  --port "$CDP_PORT" \
  --attunement "$ATTUNEMENT" \
  "$@"
