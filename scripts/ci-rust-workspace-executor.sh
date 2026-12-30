#!/usr/bin/env bash
# Scope the real executor and its one-use control credential to the Rust test step.
set -euo pipefail
: "${1:?expected the workspace test command}" "${RUNNER_TEMP:?}"
HSM_EXECUTOR_CONTROL_TOKEN=$(openssl rand -hex 32)
echo "::add-mask::$HSM_EXECUTOR_CONTROL_TOKEN"
export HSM_EXECUTOR_CONTROL_TOKEN
port_file=$(mktemp "$RUNNER_TEMP/executor-port.XXXXXXXX")
(
  cd services/executor
  export HSM_EXECUTOR_HOST=127.0.0.1 HSM_EXECUTOR_PORT=0
  unset NODE_OPTIONS
  exec node --import tsx/esm --input-type=module -e '
    import { writeFileSync } from "node:fs";
    import { startServer } from "./src/server.ts";
    const server = startServer();
    server.once("listening", () => writeFileSync(process.argv[1], String(server.address().port)));
  ' "$port_file"
) &
executor_pid=$!
cleanup() {
  kill "$executor_pid" 2>/dev/null || true
  wait "$executor_pid" 2>/dev/null || true
  rm -f "$port_file"
}
trap cleanup EXIT
for _ in {1..150}; do
  [[ -s "$port_file" ]] && break
  kill -0 "$executor_pid"
  sleep 0.1
done
[[ -s "$port_file" ]] || { echo 'Timed out waiting for the executor' >&2; exit 1; }
HSM_EXECUTOR_URL="http://127.0.0.1:$(cat "$port_file")"
export HSM_EXECUTOR_URL
curl --noproxy '*' --max-time 5 -fsS -o /dev/null "$HSM_EXECUTOR_URL/health"
HSM_CODE_MODE_LIVE_E2E=1 "$@"
