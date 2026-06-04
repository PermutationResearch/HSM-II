#!/usr/bin/env bash
set -euo pipefail

# Thin wrapper around EleutherAI lm-evaluation-harness for Company OS model gates.
# It does not install dependencies or download models; it only standardizes
# output paths and benchmark presets so results can be compared over time.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

MODEL_BACKEND="${LM_EVAL_MODEL_BACKEND:-hf}"
MODEL_ARGS="${LM_EVAL_MODEL_ARGS:-}"
TASKS="${LM_EVAL_TASKS:-hellaswag,gsm8k,arc_challenge}"
FEWSHOT="${LM_EVAL_NUM_FEWSHOT:-0}"
BATCH_SIZE="${LM_EVAL_BATCH_SIZE:-auto}"
DEVICE="${LM_EVAL_DEVICE:-}"
PRESET="${1:-smoke}"

case "$PRESET" in
  smoke)
    TASKS="${LM_EVAL_TASKS:-hellaswag,piqa}"
    FEWSHOT="${LM_EVAL_NUM_FEWSHOT:-0}"
    ;;
  reasoning)
    TASKS="${LM_EVAL_TASKS:-gsm8k,arc_challenge,hellaswag}"
    FEWSHOT="${LM_EVAL_NUM_FEWSHOT:-0}"
    ;;
  release)
    TASKS="${LM_EVAL_TASKS:-mmlu,gsm8k,hellaswag,truthfulqa,arc_challenge}"
    FEWSHOT="${LM_EVAL_NUM_FEWSHOT:-5}"
    ;;
  list)
    exec lm_eval --tasks list
    ;;
  *)
    cat >&2 <<'USAGE'
usage: scripts/lm-eval-company-os.sh [smoke|reasoning|release|list]

Required:
  LM_EVAL_MODEL_ARGS='pretrained=<hf-model-or-path>[,dtype=bfloat16]'

Optional:
  LM_EVAL_MODEL_BACKEND=hf|vllm|openai-completions|...
  LM_EVAL_TASKS=hellaswag,gsm8k
  LM_EVAL_NUM_FEWSHOT=0
  LM_EVAL_BATCH_SIZE=auto
  LM_EVAL_DEVICE=cuda:0
  LM_EVAL_OUTPUT_DIR=runs/lm-eval

Examples:
  LM_EVAL_MODEL_ARGS='pretrained=microsoft/phi-2,dtype=bfloat16' scripts/lm-eval-company-os.sh smoke
  LM_EVAL_MODEL_BACKEND=vllm LM_EVAL_MODEL_ARGS='pretrained=meta-llama/Llama-2-7b-hf,tensor_parallel_size=1' scripts/lm-eval-company-os.sh release
USAGE
    exit 2
    ;;
esac

if ! command -v lm_eval >/dev/null 2>&1; then
  cat >&2 <<'ERR'
lm_eval not found.

Install outside this script:
  pip install lm-eval

Then set LM_EVAL_MODEL_ARGS and rerun.
ERR
  exit 127
fi

if [[ -z "$MODEL_ARGS" ]]; then
  echo "LM_EVAL_MODEL_ARGS is required, e.g. pretrained=microsoft/phi-2,dtype=bfloat16" >&2
  exit 2
fi

STAMP="$(date -u +%Y%m%dT%H%M%SZ)"
SAFE_BACKEND="$(printf '%s' "$MODEL_BACKEND" | tr '/:,' '____')"
OUT_DIR="${LM_EVAL_OUTPUT_DIR:-runs/lm-eval}/${STAMP}_${PRESET}_${SAFE_BACKEND}"
mkdir -p "$OUT_DIR"

CMD=(
  lm_eval
  --model "$MODEL_BACKEND"
  --model_args "$MODEL_ARGS"
  --tasks "$TASKS"
  --num_fewshot "$FEWSHOT"
  --batch_size "$BATCH_SIZE"
  --output_path "$OUT_DIR/results.json"
  --log_samples
)

if [[ -n "$DEVICE" ]]; then
  CMD+=(--device "$DEVICE")
fi

cat > "$OUT_DIR/run_manifest.json" <<JSON
{
  "schema": "hsm.lm_eval_run_manifest.v1",
  "preset": "$PRESET",
  "model_backend": "$MODEL_BACKEND",
  "model_args": "$MODEL_ARGS",
  "tasks": "$TASKS",
  "num_fewshot": "$FEWSHOT",
  "batch_size": "$BATCH_SIZE",
  "device": "$DEVICE",
  "output_path": "$OUT_DIR/results.json",
  "note": "Academic model-quality benchmark. Does not mutate Company OS runtime policy."
}
JSON

printf '==> writing lm-eval artifacts to %s\n' "$OUT_DIR"
printf '==> %q ' "${CMD[@]}"
printf '\n'
"${CMD[@]}"

cat <<EOF

Done.
Results:  $OUT_DIR/results.json
Manifest: $OUT_DIR/run_manifest.json

Promotion rule: compare results, then create a review-only RuntimePolicyDelta
or model-routing proposal. Do not auto-activate benchmark results.
EOF
