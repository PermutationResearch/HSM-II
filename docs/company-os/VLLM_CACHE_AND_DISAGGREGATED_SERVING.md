# vLLM cache and disaggregated serving lane

This lane adds inference-backend capabilities without adding another Company OS agent loop. Company OS continues to call an OpenAI-compatible endpoint through the canonical `LlmClient`; vLLM owns model loading, KV layout, scheduling, transfer, and speculative verification.

Governance: Bead `hsm-iytz` (`runtime-expansion`), dependent on foundation gate `hsm-th1.3`.

## What is implemented

| Capability | Default | Contract |
| --- | --- | --- |
| Prefix caching | on | Emits `--enable-prefix-caching`. |
| Chunked prefill | on | Emits `--enable-chunked-prefill`; tune `HSM_VLLM_MAX_NUM_BATCHED_TOKENS` after measurement. |
| LMCache | off | Requires a real `HSM_LMCACHE_CONFIG_FILE`; emits an LMCache KV connector with a role matched to the serving profile. |
| Disaggregated prefill/decode | off | Explicit `prefill` and `decode` profiles require a KV connector. This configures workers; an external router/load balancer is still required. |
| Speculative decoding | off | Supports current JSON `--speculative-config` and an explicit legacy flag mode. Refused on prefill-only workers. |

The profile compiler validates combinations before launch, rejects managed-flag overrides, redacts API keys, and emits a SHA-256 fingerprint of the effective non-secret configuration.

## Standalone quick start

Choose and pin a vLLM release compatible with your model and hardware. The repository does not install GPU dependencies automatically.

```bash
set -a
source config/vllm-serving.env
set +a

export HSM_VLLM_MODEL=Qwen/Qwen2.5-7B-Instruct
bash scripts/vllm-up.sh --dry-run
bash scripts/vllm-up.sh
```

In another terminal:

```bash
bash scripts/vllm-smoke.sh
bash scripts/company-os-harness.sh smoke
```

For Docker:

```bash
export HSM_VLLM_USE_DOCKER=1
export HSM_VLLM_DOCKER_IMAGE=vllm/vllm-openai:<pinned-version>
bash scripts/vllm-up.sh
```

## LMCache

LMCache and vLLM must be version-compatible. Supply the plugin's real configuration file; the launcher checks that it exists and exposes it as `LMCACHE_CONFIG_FILE`.

```bash
export HSM_VLLM_LMCACHE=1
export HSM_LMCACHE_CONFIG_FILE=/absolute/path/lmcache.yaml
bash scripts/vllm-up.sh --dry-run
```

The standalone role selects `kv_role=kv_both`. Prefill and decode roles select `kv_producer` and `kv_consumer`, respectively.

## Disaggregated prefill/decode

Start each role with a separate environment and port. The example uses LMCache; a version-supported NIXL or other connector may instead be supplied with `HSM_VLLM_KV_TRANSFER_CONFIG_JSON`.

Prefill worker:

```bash
export HSM_VLLM_ROLE=prefill
export HSM_VLLM_PORT=8100
export HSM_VLLM_LMCACHE=1
export HSM_LMCACHE_CONFIG_FILE=/absolute/path/prefill-lmcache.yaml
bash scripts/vllm-up.sh
```

Decode worker:

```bash
export HSM_VLLM_ROLE=decode
export HSM_VLLM_PORT=8200
export HSM_VLLM_LMCACHE=1
export HSM_LMCACHE_CONFIG_FILE=/absolute/path/decode-lmcache.yaml
bash scripts/vllm-up.sh
```

This repository deliberately does not claim those two processes form a working disaggregated cluster by themselves. The selected vLLM/LMCache release still needs its connector-specific coordination settings and an external request router. Smoke the router or decode-facing endpoint; `vllm-smoke.sh` refuses to treat a prefill-only worker as a standalone generation service.

For an explicit connector:

```bash
export HSM_VLLM_ROLE=prefill
export HSM_VLLM_KV_TRANSFER_CONFIG_JSON='{"kv_connector":"NixlConnector","kv_role":"kv_producer"}'
```

Use only connector names and fields supported by the pinned vLLM version.

## Speculative decoding

Draft-model example for current vLLM releases:

```bash
export HSM_VLLM_SPECULATIVE_MODEL=Qwen/Qwen2.5-0.5B-Instruct
export HSM_VLLM_SPECULATIVE_TOKENS=5
export HSM_VLLM_SPECULATIVE_CLI=json
bash scripts/vllm-up.sh --dry-run
```

If the pinned release still uses legacy flags, set `HSM_VLLM_SPECULATIVE_CLI=legacy`. Model-native mechanisms can use their exact supported JSON object through `HSM_VLLM_SPECULATIVE_CONFIG_JSON`. Speculative decoding improves latency only when draft acceptance and verification cost are favorable; benchmark it per target model.

## Validation and evidence

```bash
node --test scripts/vllm-profile.test.mjs
HSM_VLLM_MODEL=org/model node scripts/vllm-profile.mjs check
bash -n scripts/vllm-up.sh
bash -n scripts/vllm-smoke.sh
```

`--dry-run` proves configuration compilation, not GPU or connector readiness. `vllm-smoke.sh` proves a serving endpoint can generate. A disaggregated deployment additionally needs connector metrics/logs proving KV production, transfer, and consumption for the same request.
