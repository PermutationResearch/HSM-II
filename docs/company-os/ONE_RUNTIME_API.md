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
| Company Console AgentChat | Next owns prompt/context and NDJSON presentation, but every company-scoped conversational, semantic-router, temporal, companion, deterministic, `native_hermes`, external `coding_worker`, and reachable `rlm_repl` model turn crosses an authenticated Rust API into a surface-tagged `RuntimeSession` | Migrated | Keep the Next layer provider-credential-free and preserve non-streaming/OpenAI-SSE parity at the Company OS runtime endpoint |
| Eval | Eval binaries → `HsmRunner` / `BaselineRunner` → `EvalRuntime` → `RuntimeSession` → root `LlmClient` executor | Migrated for model turns | Keep eval memory, scoring, judges, and promoted config outside product-runtime policy; keep real-provider conformance green |
| Meta-harness | `hsm_meta_harness` → surface-tagged `EvalRuntime` / `RuntimeSession`; `hsm_outer_loop` orchestrates artifacts and external commands but makes no provider calls | Migrated for model turns | Keep candidate search, proposal, comparison, and promotion outside lifecycle ownership |
| Native worker / NIF | `company_os_native` delegates to the native-surface execute-worker wrapper; `native_hermes`, deterministic replies, external `coding_worker`, and reachable `rlm_repl` turns enter `RuntimeSession` | Migrated for supported turns | Keep the NIF a thin adapter and preserve runtime-event parity |
| External company worker | `agent-chat-harness` or `claude-harness` company driver → Console / `execute-worker` | Indirect Company OS reuse, not runtime migration | Consume canonical `AgentEvent` terminals rather than infer success from legacy completion telemetry |
| External coding worker | `coding_worker_runtime` → `RuntimeSession` (`ExternalWorker` surface) → sandboxed NDJSON process → governed tool re-entry → Company OS settlement | Migrated | Keep successful governed-tool/receipt parity, exact-retransmit deduplication, malformed-stream failure, and process-tree cancellation conformance green |
| RLM executor worker | `rlm_repl` → `RuntimeSession` (`ExternalWorker` surface) → model-authored TypeScript → sandbox executor → execution-scoped governed bridge → durable step receipts → Company OS settlement | Migrated | Keep exact host-recorded tool pairs, structured-terminal honesty, receipt-first event projection, cancellation reconciliation, and aggregate/runtime agreement green |
| Claude/Ax harness | Separate CLI/Ax loop with `CompletionEvent` / `HarnessState` | Protocol adapter only, not migrated | Project its execution through the runtime API or explicitly isolate it from the supported Company path |
| Future ACP/A2A adapters | Not yet canonical | Contract ready | Construct a `RuntimeSession`; never create another lifecycle or terminal grammar |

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

## Closure proof still required

Gate 4 closes only after the matrix has no supported surface marked “Not
migrated” and end-to-end conformance covers event order, cancellation,
reconciliation, tool evidence, pending handoffs, terminal uniqueness, and exit
or HTTP outcome semantics. Merely wrapping an old independent loop without
mapping its tool and terminal evidence does not count as migration.
