# Provider Streaming Conformance (Runtime Program Task 15)

Provider differences stay inside `src/llm/streaming.rs`. Business logic — the
agent loop, tool cycle, Console relays — consumes only the normalized
`LlmStreamEvent` contract and never branches on the provider.

## Normalized event contract

| Event | Meaning |
|---|---|
| `Delta { text }` | Assistant-visible text fragment. |
| `Thinking { text }` | Provider-separated reasoning. Never merged into `Delta`. |
| `ToolCallDelta { index, id, name, arguments_fragment }` | Fragments sharing an `index` concatenate, in arrival order, into complete JSON arguments. `id`/`name` arrive on the fragment that opens the call. |
| `Done { model, usage, provider }` | The only successful terminal. EOF before the provider's terminal marker is an **error**, never a fabricated `Done`. |

All parsers consume raw byte chunks (`openai_sse_events`, `anthropic_sse_events`,
`ollama_ndjson_events`; the `*_stream` wrappers adapt `reqwest::Response`).
Incomplete multibyte UTF-8 chunk tails are buffered (`drain_valid_utf8`);
truly invalid bytes become U+FFFD so a stream cannot wedge.

## Per-provider mapping

| Concern | OpenAI/OpenRouter-compatible SSE | Anthropic Messages SSE | Ollama `/api/chat` NDJSON |
|---|---|---|---|
| Framing | `data: {json}` lines | `event:` + `data:` lines | one JSON object per line |
| Text | `choices[0].delta.content` | `content_block_delta` → `delta.text` | `message.content` (incremental or cumulative; only the new suffix is emitted) |
| Thinking | `delta.reasoning_content` or `delta.reasoning` | `content_block_delta` → `delta.thinking` | `message.thinking` |
| Tool calls | `delta.tool_calls[]` (`index`, opener carries `id`/`function.name`, `function.arguments` fragments) | `content_block_start` (`tool_use` opens the call) + `input_json_delta.partial_json` fragments | not mapped |
| Usage | `usage` on the final chunk | `message_start.message.usage.input_tokens` merged with `message_delta.usage.output_tokens` | `prompt_eval_count` + `eval_count` on the `done` frame |
| Terminal | `data: [DONE]` | `event: message_stop` | `"done": true` |
| EOF before terminal | error | error | error |
| Ignored noise | comment lines (`:`), empty lines | `ping`/unknown events, `content_block_stop` | empty lines |

Retry handling lives in `src/llm/client.rs`: `LlmHttpError.retry_after_ms` is
parsed from the `Retry-After` header (delta-seconds and HTTP-date forms), and
`effective_retry_delay` floors the backoff with a 60s cap on retryable errors.

## Evidence

- `tests/provider_streaming_conformance.rs` — the conformance matrix.
  Synthetic-chunk tests cover UTF-8 tails, tool-JSON accumulation, thinking
  separation, usage accounting, abort, and EOF-before-terminal per provider.
- `tests/fixtures/llm_streaming/` — VCR-style transcripts replayed at several
  chunk sizes (including sizes that split multibyte characters); each replay
  must produce identical canonical events.
- `tests/fixtures/llm_streaming/manifest.json` — the evidence manifest:
  per-fixture SHA-256, provenance, and what each transcript proves. The
  `fixture_manifest_is_complete_and_hashes_match` test fails on hash drift or
  unlisted fixtures; `fixtures_contain_no_credential_material` enforces the
  redaction rules.

### Fixture provenance (clean-room)

Transcripts are hand-authored from public provider wire-format documentation.
No recorded customer or developer traffic was used, and no credential ever
existed in these files — identifiers are fixture-namespaced
(`chatcmpl-fixture-*`, `msg_fixture_*`, `call_fixture_*`, `toolu_fixture_*`).

## Adding a provider

1. Implement a byte-chunk parser in `src/llm/streaming.rs` that emits only
   `LlmStreamEvent`; EOF before the provider terminal must be an error.
2. Add synthetic-chunk tests for every row of the mapping table above.
3. Add a hand-authored fixture transcript, list it in `manifest.json` with its
   SHA-256 and a `proves` list, and add a replay test over
   `REPLAY_CHUNK_SIZES`.
4. Do not add provider branching outside `src/llm/` — business logic consumes
   the normalized events only.
