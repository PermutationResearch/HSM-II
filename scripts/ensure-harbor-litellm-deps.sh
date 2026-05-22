#!/usr/bin/env bash
# Install optional LiteLLM deps into the `uv tool install harbor` venv.
# Without botocore, Harbor prints warnings on every run:
#   "could not pre-load bedrock-runtime / sagemaker-runtime response stream shape"
#
# Usage (sourced):
#   source "$(dirname "$0")/ensure-harbor-litellm-deps.sh"
#   ensure_harbor_litellm_deps
#
set -euo pipefail

harbor_python() {
  local h
  h="$(command -v harbor 2>/dev/null || true)"
  if [[ -z "$h" || ! -f "$h" ]]; then
    return 1
  fi
  local shebang
  shebang="$(head -1 "$h" | tr -d '\r')"
  shebang="${shebang#\#!}"
  [[ -n "$shebang" && -x "$shebang" ]] || return 1
  echo "$shebang"
}

ensure_harbor_litellm_deps() {
  if ! command -v uv >/dev/null 2>&1; then
    echo "warning: uv not found; skip harbor litellm deps (install: brew install uv)" >&2
    return 0
  fi
  local py
  py="$(harbor_python)" || {
    echo "warning: harbor CLI not found; skip litellm deps" >&2
    return 0
  }
  if "$py" -c "import botocore" >/dev/null 2>&1; then
    return 0
  fi
  echo "Installing botocore into harbor tool env (silences LiteLLM Bedrock/SageMaker preload warnings)…"
  uv pip install --python "$py" botocore >/dev/null
}
