# Token counting: one interface, per-model backends

> **Current capability:** Every token estimate in the monolith goes through
> `hsm_agent_context::TokenCounter` or its bytes ÷ 4 helpers. Budgets that know
> their model route (AgentChat context management, the personal agent's
> history clipping) count with a per-model counter from
> `llm::token_counting::counter_for_model`. That counter uses the model's own
> `tokenizer.json` when one is configured. Otherwise it uses a bytes-per-token
> ratio learned from the prompt token counts providers report, and bytes ÷ 4
> until it has learned one.
>
> **Not established:** Exact counts for hosted models (Anthropic, OpenAI,
> Gemini do not publish tokenizers), a `count_tokens` preflight call, and
> calibration persisted across restarts.

## Interface

`crates/hsm-agent-context/src/token_count.rs`:

| Item | Use |
|---|---|
| `approx_tokens(bytes)`, `approx_text_tokens(text)` | The bytes ÷ 4 ceiling. Used where no model route is known: memory chunk `token_count`, web-extract estimates, repository-map size, LCM, the Honcho context packer, RLM tool prompt size. |
| `TokenCounter` trait | `count_text`, `count_bytes` (for serialized material with no text, such as JSON envelopes and image estimates), `is_length_proportional`, `source`. |
| `ApproxTokenCounter` | bytes ÷ 4. Default for `ContextManager`. |
| `CalibratedTokenCounter` | bytes ÷ a learned ratio. Counts exactly like bytes ÷ 4 until `CALIBRATION_MIN_SAMPLES` (3) observations are recorded. |
| `HfTokenizerCounter` (feature `hf-tokenizers`) | Exact counts from a Hugging Face `tokenizer.json` (`tokenizers` 0.22, pure-Rust `fancy-regex` backend). |
| `estimate_items_tokens_with(counter, items)` | Transcript estimates. A length-proportional counter charges the whole serialized item by its length. A tokenizer counts the text fields and charges the envelope by bytes. |

`ContextManager::set_token_counter` and
`ProviderTurnExecutor::token_counter` attach a counter. The counter survives
a later `context_config`/`minimal_limits`. Byte-capped receipted truncation
(`truncate_middle_with_token_budget`, record-time tool-output caps) stays
bytes ÷ 4 on purpose: its receipts state bytes-derived counts.

## Selection per model route

`src/llm/token_counting.rs` keys counters by `model_key(model)`. The key is
lower-cased, has any `openrouter/` prefix removed, and has every character
outside `[a-z0-9._-]` replaced by `_`. For example,
`openrouter/qwen/qwen3-coder:free` becomes `qwen_qwen3-coder_free`.

1. **Tokenizer:** used when the build has `--features hf-tokenizers` and
   `$HSM_TOKENIZER_DIR/<model key>.json` exists. Files are probed once per
   model per process, so add a file and restart to pick it up. A rejected file
   logs a warning and falls through to step 2.
2. **Provider-calibrated:** the ratio is fed from three places that already
   have provider usage:
   - `agent_transport_adapter::dispatch`, the AgentChat path. It measures
     message text, tool-call names and arguments, and the serialized tool
     schemas.
   - `OllamaClient::chat_turns`, cloud routes only.
   - `LlmClient::chat`.

   Each observation needs at least 256 prompt bytes. Ratios are clamped to
   1–12 bytes/token and smoothed with an exponential moving average (α = 0.2).
3. **bytes ÷ 4:** used until step 2 has 3 samples.

Local Ollama is never used for calibration. Its `prompt_eval_count` covers
only the prompt tokens it did not serve from its KV cache, which would inflate
the learned ratio.

### Why no `count_tokens` preflight

Anthropic (`/v1/messages/count_tokens`) and Gemini (`countTokens`) can count
a prompt server-side, but that costs a network round-trip on every budget
check, and those checks run synchronously while a prompt is assembled.
Providers already return prompt token counts in `usage` after every call, so
calibrating from those costs nothing extra. AgentChat's `ContextManager`
already treats the provider-reported total as its primary measure. The
counter only estimates the local tail recorded since the last model call.

## Behavior changes from unifying (2026-10-08)

| Site | Before | After |
|---|---|---|
| `memory_engine` chunk `token_count` | whitespace word count | bytes ÷ 4 (≈1.4× higher for English prose). Existing rows are unchanged. |
| `LcmContext::estimate_tokens` | bytes ÷ 4, floor | bytes ÷ 4, ceiling (+1 for any non-multiple of 4) |
| `company_web_extract` estimates | chars ÷ 4 | bytes ÷ 4 (higher for non-ASCII text) |
| `TokenEncoder::count_tokens` | hashed whitespace words | bytes ÷ 4 |
| personal-agent history clip under a Company contract | chars × 4 budget | the route's counter (identical to bytes ÷ 4 until calibrated) |
| `memory.rs`, Honcho packer, RLM, repository map, `http_worker` context accounting, enhanced-agent prompt diagnostics | bytes or chars ÷ 4, duplicated | the shared helper or the route counter (numerically unchanged for ASCII) |

Not changed: `hsm-agent-tools`' code-mode output truncation keeps its own
bytes ÷ 4 constant. That crate is the dependency-light tool ABI, and the value
is a byte-budget receipt identical to `approx_tokens`. Vendored
`third_party/nanocodex` is untouched.

## When to revisit: `toks`

[`actual-computer/toks`](https://github.com/actual-computer/toks) (Apache-2.0
from v0.3.2) is a C/assembly tokenizer that produces the same IDs as Hugging
Face `tokenizers` at 13–151× its speed. It is not adopted today: Company OS
tokenizes kilobytes per request, so the pure-Rust `tokenizers` crate is fast
enough, and toks would add a C ABI with `unsafe` bindings, a clang 21 build
and per-platform binaries.

Revisit when any of these holds:

- Company OS runs its own inference or embedding server, so tokenization
  sits on the request hot path at volume.
- Profiling shows `HfTokenizerCounter` above ~1% of a turn's wall time.
- toks ships a maintained Rust crate, or wheels on PyPI for the Python
  harnesses.

An adoption would be one more `TokenCounter` implementation behind its own
feature, selected in `TokenCounterRegistry::tokenizer`. No call site changes.

## Verification

```bash
cargo test -p hsm-agent-context
cargo test -p hsm-agent-context --features hf-tokenizers --lib token_count
cargo test -p hsm-agent-transport --test stack token_counter_survives
bash scripts/cargo-reliable.sh check --lib
bash scripts/cargo-reliable.sh check --lib --features hf-tokenizers
bash scripts/cargo-reliable.sh test --lib -- token_counting harness::context_tier \
  lcm::tests::test_token_estimation company_web_extract context_packer \
  model_gateway::tests memory_engine
```
