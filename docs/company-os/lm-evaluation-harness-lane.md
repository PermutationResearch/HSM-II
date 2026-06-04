# LM Evaluation Harness Lane

Company OS now has three distinct evaluation lanes:

| Lane | Measures | Use for |
| --- | --- | --- |
| `lm-evaluation-harness` | Academic model quality on standardized tasks | Model choice, release notes, regression tracking |
| `hsm-eval` / `hsm_meta_harness` | HSM runner behavior vs baseline on repo-native tasks | Memory/tool/prompt harness tuning |
| Company OS `meta_harness.py` | Live agent-chat workflow quality | Worker dispatch, tool use, finalization, company KPIs |

Do not mix these scores. A model can score well on MMLU/GSM8K and still fail
Company OS tool loops; a small local model can pass a Company OS smoke while
being weak on broad academic reasoning.

## Wrapper

```bash
scripts/lm-eval-company-os.sh [smoke|reasoning|release|list]
```

The wrapper requires `lm_eval` to already be installed:

```bash
pip install lm-eval
```

It writes artifacts under:

```text
runs/lm-eval/<timestamp>_<preset>_<backend>/
  results.json
  run_manifest.json
```

## Presets

| Preset | Default tasks | Few-shot | Purpose |
| --- | --- | --- | --- |
| `smoke` | `hellaswag,piqa` | 0 | Fast sanity check |
| `reasoning` | `gsm8k,arc_challenge,hellaswag` | 0 | Reasoning/common-sense gate |
| `release` | `mmlu,gsm8k,hellaswag,truthfulqa,arc_challenge` | 5 | Release-style report |
| `list` | harness task list | n/a | Discover installed tasks |

All defaults can be overridden:

```bash
LM_EVAL_MODEL_ARGS='pretrained=microsoft/phi-2,dtype=bfloat16' \
  scripts/lm-eval-company-os.sh smoke

LM_EVAL_MODEL_BACKEND=vllm \
LM_EVAL_MODEL_ARGS='pretrained=meta-llama/Llama-2-7b-hf,tensor_parallel_size=1,dtype=auto' \
  scripts/lm-eval-company-os.sh release

LM_EVAL_TASKS='mmlu_stem,gsm8k' \
LM_EVAL_NUM_FEWSHOT=5 \
LM_EVAL_BATCH_SIZE=auto \
LM_EVAL_DEVICE=cuda:0 \
LM_EVAL_MODEL_ARGS='pretrained=/path/to/checkpoint,tokenizer=/path/to/checkpoint' \
  scripts/lm-eval-company-os.sh reasoning
```

## Company OS Promotion Rule

Academic benchmark results are evidence, not runtime policy.

Safe flow:

```text
lm_eval results.json
  -> compare model/regression table
  -> propose RuntimePolicyDelta or model-routing change
  -> verifier review
  -> activate runtime policy version
  -> agent-chat/meta-harness confirms live workflow quality
```

A benchmark improvement can justify a proposed model route, but activation
still requires Company OS workflow evidence because the live product depends on
tool use, memory grounding, structured output, latency, and cost.

## Recommended Gates

For local development:

1. Run `smoke` on the candidate model.
2. Run Company OS `bash scripts/company-os-harness.sh smoke`.
3. If both pass, create a review-only RuntimePolicyDelta for model routing.

For release:

1. Run `release`.
2. Run the 8-task Company OS agent-chat meta-harness.
3. Attach both artifact paths to the policy delta evidence.
4. Activate only after reviewer approval.
