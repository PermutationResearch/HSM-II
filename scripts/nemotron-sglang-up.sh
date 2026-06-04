#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

if [[ -f "${ROOT_DIR}/config/nemotron-sglang.env" ]]; then
  # shellcheck source=/dev/null
  set -a
  source "${ROOT_DIR}/config/nemotron-sglang.env"
  set +a
fi

MODEL="${HSM_AGENT_CHAT_MODEL:-nvidia/Nemotron-Labs-Diffusion-8B}"
HOST="${HSM_SGLANG_HOST:-0.0.0.0}"
PORT="${HSM_SGLANG_PORT:-30000}"
MODE="${HSM_NEMOTRON_DECODING_MODE:-linear_spec_lora}"
IMAGE="${HSM_SGLANG_DOCKER_IMAGE:-lmsysorg/sglang:latest}"
HF_CACHE="${HF_HOME:-${HOME}/.cache/huggingface}"

echo "[nemotron-sglang] model=${MODEL}"
echo "[nemotron-sglang] host=${HOST} port=${PORT}"
echo "[nemotron-sglang] hsm_decoding_mode=${MODE}"
echo "[nemotron-sglang] extra_args=${HSM_SGLANG_EXTRA_ARGS:-<none>}"

extra_args=()
if [[ -n "${HSM_SGLANG_EXTRA_ARGS:-}" ]]; then
  # Intentional shell-style splitting for operator-supplied SGLang flags.
  # shellcheck disable=SC2206
  extra_args=(${HSM_SGLANG_EXTRA_ARGS})
fi

if [[ "${HSM_SGLANG_USE_DOCKER:-0}" == "1" ]]; then
  docker_args=(run --rm --gpus all --shm-size 32g --ipc=host -p "${PORT}:${PORT}" -v "${HF_CACHE}:/root/.cache/huggingface")
  if [[ -n "${HF_TOKEN:-}" ]]; then
    docker_args+=(--env "HF_TOKEN=${HF_TOKEN}")
  fi
  exec docker "${docker_args[@]}" "${IMAGE}" \
    python3 -m sglang.launch_server \
      --model-path "${MODEL}" \
      --host "${HOST}" \
      --port "${PORT}" \
      "${extra_args[@]}"
fi

if ! python3 -c 'import sglang' >/dev/null 2>&1; then
  echo "[nemotron-sglang] Python package 'sglang' is not importable." >&2
  echo "[nemotron-sglang] Install it in your active environment, or set HSM_SGLANG_USE_DOCKER=1." >&2
  exit 127
fi

exec python3 -m sglang.launch_server \
  --model-path "${MODEL}" \
  --host "${HOST}" \
  --port "${PORT}" \
  "${extra_args[@]}"
