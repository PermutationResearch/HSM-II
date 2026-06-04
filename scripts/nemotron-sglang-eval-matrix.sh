#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MODES=("${@:-ar dlm linear_spec_lora}")

for mode in ${MODES[*]}; do
  echo "[nemotron-sglang-eval] mode=${mode}"
  (
    cd "${ROOT_DIR}"
    set -a
    source config/nemotron-sglang.env
    set +a
    export HSM_NEMOTRON_DECODING_MODE="${mode}"
    export HSM_META_HARNESS_CANDIDATE_ID="nemotron-${mode}-$(date +%Y%m%dT%H%M%S)"
    bash scripts/nemotron-sglang-smoke.sh "Return one concise sentence for a Company OS smoke test."
    bash scripts/company-os-harness.sh smoke
  )
done
