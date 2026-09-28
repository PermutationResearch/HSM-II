#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
runtime_root="${OPENJEV_RUNTIME_ROOT:-$repo_root/.cache/openjev/runtime}"
assets_file="${OPENJEV_ASSETS_FILE:-$repo_root/.cache/openjev/assets.json}"
python_bin="$runtime_root/.venv-mlx/bin/python"

if [[ ! -f "$runtime_root/decisionmaking/server.py" || ! -x "$python_bin" ]]; then
  echo "Local OpenJev runtime is missing at $runtime_root" >&2
  exit 1
fi
if [[ ! -f "$assets_file" ]]; then
  echo "Local OpenJev assets file is missing at $assets_file" >&2
  exit 1
fi

exec env DECISION_BACKEND=mlx DECISION_ASSETS="$assets_file" \
  "$python_bin" -m uvicorn decisionmaking.server:app \
  --app-dir "$runtime_root" --host 127.0.0.1 --port 8766
