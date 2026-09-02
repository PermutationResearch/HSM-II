#!/usr/bin/env bash
# Ensure .venv-meta-harness has PyYAML + httpx + jsonschema. Source from other scripts:
#   . "$(dirname "$0")/meta-harness/ensure_venv.sh"
#   PYTHON="$(meta_harness_python "$REPO_ROOT")"
set -euo pipefail

meta_harness_python() {
  local root="${1:?repo root required}"
  local venv="${root}/.venv-meta-harness"
  local req="${root}/scripts/meta-harness/requirements.txt"
  if [[ -x "${venv}/bin/python3" ]] && "${venv}/bin/python3" -c "import yaml, httpx, jsonschema" 2>/dev/null; then
    echo "${venv}/bin/python3"
    return
  fi
  if command -v python3 &>/dev/null && python3 -c "import yaml, httpx, jsonschema" 2>/dev/null; then
    command -v python3
    return
  fi
  echo "Bootstrapping meta-harness venv at ${venv}…" >&2
  python3 -m venv "${venv}"
  "${venv}/bin/pip" install -q -r "${req}"
  echo "${venv}/bin/python3"
}
