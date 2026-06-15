# Nemotron-Labs-Diffusion SGLang lane

This is the first Company OS integration lane for NVIDIA's Nemotron-Labs-Diffusion family:

- **Model:** `nvidia/Nemotron-Labs-Diffusion-8B` by default.
- **Serving contract:** local SGLang OpenAI-compatible server on `http://127.0.0.1:30000/v1`.
- **Company OS provider:** `HSM_AGENT_CHAT_PROVIDER=sglang`.
- **Worker provider order:** `HSM_LLM_PROVIDER_ORDER=sglang`.

Sources:

- Hugging Face model card: <https://huggingface.co/nvidia/Nemotron-Labs-Diffusion-8B>
- Upstream repo: <https://github.com/NVlabs/Nemotron-Labs-Diffusion>

## Why this lane

Nemotron-Labs-Diffusion is a tri-mode language model: autoregressive decoding, diffusion decoding, and linear self-speculation where diffusion drafts and AR verifies. HSM-II treats that as a runtime policy choice around the same Company OS harness, not as a new agent loop.

## Quick start

```bash
set -a && source config/nemotron-sglang.env && set +a
bash scripts/nemotron-sglang-up.sh
```

In another terminal:

```bash
bash scripts/nemotron-sglang-smoke.sh
bash scripts/company-os-harness.sh smoke
```

`scripts/nemotron-sglang-up.sh` follows the model card's SGLang launch shape:

```bash
python3 -m sglang.launch_server \
  --model-path "nvidia/Nemotron-Labs-Diffusion-8B" \
  --host 127.0.0.1 \
  --port 30000
```

Use `--host 0.0.0.0` only on an isolated host or behind an authenticated private
gateway. The SGLang server exposes an OpenAI-compatible generation API.

Use Docker instead of local Python with:

```bash
HSM_SGLANG_USE_DOCKER=1 bash scripts/nemotron-sglang-up.sh
```

## Decoding policy

`HSM_NEMOTRON_DECODING_MODE` is the HSM runtime-policy label surfaced in the console badge and harness artifacts.

| Mode | Intended use |
| --- | --- |
| `ar` | Correctness/reference mode. |
| `dlm` | Diffusion drafting / throughput experiment mode. |
| `linear_spec_lora` | Default single-user agent lane: diffusion drafter plus AR verification, with LoRA-enhanced drafter when the server is launched that way. |

The OpenAI-compatible chat API does not standardize these tri-mode knobs. Keep exact upstream SGLang flags in `HSM_SGLANG_EXTRA_ARGS` rather than hard-coding speculative request fields into Company OS.

## Eval matrix

Run all three policy labels against the same Company OS smoke harness:

```bash
bash scripts/nemotron-sglang-eval-matrix.sh
```

Run one mode:

```bash
bash scripts/nemotron-sglang-eval-matrix.sh linear_spec_lora
```

Compare against the local Ollama baseline:

```bash
bash scripts/company-os-harness.sh smoke
```

Score columns to compare:

- tool calls
- `finalize_response`
- latency
- completion tokens
- worker timeout rate
