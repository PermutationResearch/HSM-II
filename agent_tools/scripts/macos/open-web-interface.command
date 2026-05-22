#!/bin/bash
set -euo pipefail

DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$DIR/../../.." && pwd)"
WEB_DIR="$REPO_ROOT/web_interface"
PORT=8080
LOG_FILE="/tmp/hsmii-web-interface.log"

if [ ! -d "$WEB_DIR" ]; then
  echo "web_interface directory not found: $WEB_DIR"
  exit 1
fi

if lsof -Pi :"$PORT" -sTCP:LISTEN -t >/dev/null 2>&1; then
  echo "Port $PORT is already in use. Reusing existing server."
else
  echo "Starting web_interface on http://localhost:$PORT ..."
  (
    cd "$WEB_DIR"
    nohup python3 -m http.server "$PORT" --bind 127.0.0.1 >"$LOG_FILE" 2>&1 &
  )
fi

for i in $(seq 1 20); do
  if curl -sf "http://127.0.0.1:$PORT/" >/dev/null 2>&1; then
    open "http://localhost:$PORT/"
    echo "Opened http://localhost:$PORT/"
    exit 0
  fi
  sleep 0.25
done

echo "Server did not become ready on http://localhost:$PORT/"
echo "Check logs: $LOG_FILE"
exit 1
