# One Runtime API

Bead: `hsm-th1.5`

`hsm-agent-runtime::RuntimeSession` is the surface-neutral API above the
kernel-owned lifecycle. It accepts a `TurnExecutor` supplied by the embedder and
owns the mechanics that must not drift between surfaces:

- prompt acceptance through `hsm-agent-core::Agent`;
- ordered observation of the exact `AgentEvent` stream;
- cancellation followed by draining through the driver terminal;
- exactly one driver-owned `run.completed` or `run.failed` event;
- agreement between that event and the typed `TurnResult` / `AgentError`;
- observer failure cancellation and drain before a persistent session is reused.

Executors can no longer emit `run.started`, `run.completed`, or `run.failed`
through `EventSink`; those lifecycle names are reserved for the kernel driver.

## Entrypoint matrix

This matrix is a migration ledger, not a claim that Gate 4 is already closed.

| Surface | Current path | Runtime API status | Remaining cutover |
|---|---|---|---|
| Headless CLI | `hsm-agent-cli` → `ProviderTurnExecutor` | Migrated to `RuntimeSession::run_turn` | Keep real-process JSONL parity green |
| Company Console AgentChat | Next owns prompt/context and NDJSON presentation, but every company-scoped conversational, semantic-router, temporal, companion, deterministic, `hsm_native_worker`, external `coding_worker`, and reachable `rlm_repl` model turn crosses an authenticated Rust API into a surface-tagged `RuntimeSession` | Migrated | Keep the Next layer provider-credential-free and preserve non-streaming/OpenAI-SSE parity at the Company OS runtime endpoint |
| Eval | Eval binaries → `HsmRunner` / `BaselineRunner` → `EvalRuntime` → `RuntimeSession` → root `LlmClient` executor | Migrated for model turns | Keep eval memory, scoring, judges, and promoted config outside product-runtime policy; keep real-provider conformance green |
| Meta-harness | `hsm_meta_harness` → surface-tagged `EvalRuntime` / `RuntimeSession`; `hsm_outer_loop` orchestrates artifacts and external commands but makes no provider calls | Migrated for model turns | Keep candidate search, proposal, comparison, and promotion outside lifecycle ownership |
| Native worker / NIF | `company_os_native` delegates to the native-surface execute-worker wrapper; `hsm_native_worker`, deterministic replies, external `coding_worker`, and reachable `rlm_repl` turns enter `RuntimeSession` | Migrated for supported turns | Keep the NIF a thin adapter and preserve runtime-event parity |
| External company clients | `agent-chat-harness` is a headless client of the canonical Console stream; the extracted `claude-harness` company driver is retained only as standalone protocol/eval tooling | Canonical client path migrated; legacy wrapper isolated | Do not admit or settle Company tasks through legacy `CompletionEvent` inference |
| External coding worker | `coding_worker_runtime` → `RuntimeSession` (`ExternalWorker` surface) → sandboxed NDJSON process → governed tool re-entry → Company OS settlement | Migrated | Keep successful governed-tool/receipt parity, exact-retransmit deduplication, malformed-stream failure, and process-tree cancellation conformance green |
| RLM executor worker | `rlm_repl` → `RuntimeSession` (`ExternalWorker` surface) → model-authored TypeScript → sandbox executor → execution-scoped governed bridge → durable step receipts → Company OS settlement | Migrated | Keep exact host-recorded tool pairs, structured-terminal honesty, receipt-first event projection, cancellation reconciliation, and aggregate/runtime agreement green |
| ACP editor hosts | `hsm_acp` → authenticated host handoff → `RuntimeSession` (`ProtocolAdapter` surface) → canonical transport | Supported protocol adapter | Keep tenant/principal/scopes host-verified; ACP owns no Company admission, ledger mutation authority, or terminal grammar |
| Claude/Ax harness | Separate CLI/Ax loop with `CompletionEvent` / `HarnessState`; absent from the Company execution registry, rejected by controlled execute, unavailable to execution profiles, and disabled as an AgentChat finalizer | Explicitly isolated protocol/eval tooling | It may observe or score a completed runtime turn, but cannot author Company execution success |
| Future A2A adapters | Not yet canonical | Contract ready | Construct a `RuntimeSession`; never create another lifecycle or terminal grammar |

The Next process is provider-credential-free. Provider keys, base URLs, and
provider lifecycle configuration belong to the authenticated Rust Company OS
runtime/API service; the console may carry only the Company API bearer boundary
and safe routing settings such as `HSM_CONSOLE_URL`. Standalone/eval harness
helpers are not Company turn backends.

## Terminal contract

Only these combinations are valid:

| Driver terminal | Typed result | Surface outcome |
|---|---|---|
| `run.completed` | `Ok(TurnResult)` | success |
| `run.failed` | `Err(AgentError)` | failure |

Every other pairing is a `RuntimeError::TerminalMismatch`. A pending handoff,
waiting approval, unresolved external interaction, ambiguous provider outcome,
or reconciliation requirement is not success. The responsible adapter returns
an `AgentError`, so the kernel emits `run.failed`; a later resume is a new
admitted turn with its own evidence.

## Closure proof

The matrix has no supported surface marked “Not migrated.” Shared and
surface-specific conformance covers event order, cancellation, reconciliation,
tool evidence, pending handoffs, terminal uniqueness, and exit or HTTP outcome
semantics. The legacy HTTP harness was isolated instead of wrapping its
independent inferred lifecycle around the runtime.
