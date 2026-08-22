#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${ROOT_DIR}"

if [[ -f "${HSM_VLLM_ENV_FILE:-${ROOT_DIR}/config/vllm-serving.env}" ]]; then
  # shellcheck source=/dev/null
  set -a
  source "${HSM_VLLM_ENV_FILE:-${ROOT_DIR}/config/vllm-serving.env}"
  set +a
fi

usage() {
  cat <<'USAGE'
usage: bash scripts/vllm-up.sh [--check|--dry-run|--manifest]

  --check      Validate configuration and local/Docker prerequisites.
  --dry-run    Print the redacted command manifest without launching.
  --manifest   Print the redacted command manifest as JSON.

Configure with config/vllm-serving.env or HSM_VLLM_* environment variables.
USAGE
}

mode="launch"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --check) mode="check"; shift ;;
    --dry-run|--manifest) mode="manifest"; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "vllm-up: unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done

# A container-local loopback bind is unreachable through Docker's published
# port. The smoke/client side still uses HSM_VLLM_BASE_URL on 127.0.0.1.
if [[ "${HSM_VLLM_USE_DOCKER:-0}" == "1" && "${HSM_VLLM_HOST:-127.0.0.1}" == "127.0.0.1" ]]; then
  export HSM_VLLM_HOST=0.0.0.0
fi

profile_json="$(node scripts/vllm-profile.mjs manifest)"
launch_args=()
while IFS= read -r line; do
  [[ -n "${line}" ]] && launch_args+=("${line}")
done < <(node scripts/vllm-profile.mjs args)

lmcache_raw="$(printf '%s' "${HSM_VLLM_LMCACHE:-0}" | tr '[:upper:]' '[:lower:]')"
case "${lmcache_raw}" in
  1|true|yes|on) lmcache_enabled=1 ;;
  *) lmcache_enabled=0 ;;
esac
lmcache_config=""
if [[ "${lmcache_enabled}" == "1" ]]; then
  lmcache_config="${HSM_LMCACHE_CONFIG_FILE:-}"
fi
if [[ "${lmcache_enabled}" == "1" && ! -f "${lmcache_config}" ]]; then
  echo "vllm-up: HSM_LMCACHE_CONFIG_FILE does not exist: ${lmcache_config}" >&2
  exit 2
fi
if [[ "${mode}" == "manifest" ]]; then
  printf '%s\n' "${profile_json}"
  exit 0
fi

if [[ "${HSM_VLLM_USE_DOCKER:-0}" == "1" ]]; then
  command -v docker >/dev/null 2>&1 || { echo "vllm-up: docker is not installed" >&2; exit 127; }
  if [[ "${mode}" == "check" ]]; then
    echo "vllm-up: profile and Docker prerequisite valid"
    exit 0
  fi

  image="${HSM_VLLM_DOCKER_IMAGE:-vllm/vllm-openai:latest}"
  port="${HSM_VLLM_PORT:-8000}"
  hf_cache="${HF_HOME:-${HOME}/.cache/huggingface}"
  docker_args=(run --rm --gpus all --shm-size "${HSM_VLLM_SHM_SIZE:-16g}" --ipc=host -p "${port}:${port}" -v "${hf_cache}:/root/.cache/huggingface")
  if [[ -n "${HF_TOKEN:-}" ]]; then
    docker_args+=(--env "HF_TOKEN=${HF_TOKEN}")
  fi
  if [[ -n "${lmcache_config}" ]]; then
    docker_config="/etc/lmcache/config.yaml"
    docker_args+=(-v "${lmcache_config}:${docker_config}:ro" --env "LMCACHE_CONFIG_FILE=${docker_config}")
  fi
  if [[ -n "${HSM_VLLM_DOCKER_EXTRA_ARGS_JSON:-}" ]]; then
    docker_extra=()
    while IFS= read -r line; do
      [[ -n "${line}" ]] && docker_extra+=("${line}")
    done < <(HSM_JSON="${HSM_VLLM_DOCKER_EXTRA_ARGS_JSON}" python3 -c 'import json, os; value=json.loads(os.environ["HSM_JSON"]); assert isinstance(value,list) and all(isinstance(x,str) and x for x in value); print("\n".join(value))')
    docker_args+=("${docker_extra[@]}")
  fi
  echo "[vllm-up] profile=${profile_json}"
  exec docker "${docker_args[@]}" "${image}" "${launch_args[@]}"
fi

command -v vllm >/dev/null 2>&1 || {
  echo "vllm-up: vllm is not installed; install a pinned supported version or set HSM_VLLM_USE_DOCKER=1" >&2
  exit 127
}
if [[ "${mode}" == "check" ]]; then
  echo "vllm-up: profile and local vLLM prerequisite valid"
  exit 0
fi

echo "[vllm-up] profile=${profile_json}"
if [[ -n "${lmcache_config}" ]]; then
  export LMCACHE_CONFIG_FILE="${lmcache_config}"
fi
exec vllm "${launch_args[@]}"
