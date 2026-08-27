# HSM-II minimal runtime

Status: implemented minimal-runtime contract for the embeddable agent harness.

This map is intentionally separate from the complete Company OS maps. The
complete maps describe product authority, persistence, workers, UI, and
research. This map describes the smallest process that can accept one request
and delegate inference without installing a language runtime.

## Dependency direction

```text
Company OS / Console / research / evals
                 |
          host and embedding adapters
                 |
            hsm-agent-cli
              ├──> hsm-agent-runtime ─────────> hsm-agent-core
              ├──> hsm-agent-provider-http ───> hsm-agent-transport
              ├──> hsm-agent-tools ───────────> hsm-agent-core
              └──> hsm-agent-transport ───────> core / context / minimal tool ABI

            hsm-agent-provider-http
              ├──> native HTTP/TLS
              └──> hosted JS Fetch / WASI HTTP
```

The kernel must not depend on Company OS, Postgres, a provider SDK, MCP,
Wasmtime, the full SkillBank, or a concrete tool registry. Company OS may
embed the kernel and supply adapters; the reverse dependency is prohibited.

The current reusable seam is distributed across:

- `crates/hsm-agent-core`: lifecycle, cancellation, prompts, and typed events;
- `crates/hsm-agent-runtime`: one session and ordered observation;
- `crates/hsm-agent-context`: in-memory transcript and bounded context;
- `crates/hsm-agent-transport`: provider-neutral attempts, recovery, and tool
  loop;
- `crates/hsm-agent-provider-http`: generic, OpenAI-compatible, Anthropic, and
  keyless local HTTP codecs above native Reqwest and hosted-JS Fetch adapters;
- `crates/hsm-agent-cli`: the native stdin/stdout adapter, typed tool ABI
  consumer, and explicitly enabled lazy MCP bridge;
- `crates/hsm-agent-adapters`: product-side implementations.

MCP, full skills, persistence, telemetry, and plugin execution are optional
adapters. They must not be required to accept the first input.
`hsm-agent-tools` defaults to the typed tool ABI only. Minimal consumers keep
defaults disabled explicitly, while the root Company OS composition opts into
`full`; code mode, search, MCP, schema generation, and web-search wire modules
are feature-selected rather than crate defaults.

## Cold-start contract

For `hsm_agent`, a valid invocation follows this order:

```text
parse argv
  -> read --prompt or the first newline-delimited stdin frame
  -> input accepted
  -> validate basic provider-only arguments
  -> construct the current-thread async runtime
  -> resolve credentials and construct the provider adapter
  -> open the journal or replay recording
  -> execute the turn
```

Before input acceptance, the application must not:

- construct Tokio or a thread pool;
- scan the filesystem or discover dotenv/config files;
- open, lock, or replay a journal;
- read a replay recording;
- read credentials;
- connect to a provider or MCP server;
- initialize telemetry;
- build a full tool or skill catalog.

The executable loader and operating system libraries necessarily perform their
own loading work. The contract is zero application-originated filesystem and
network setup before the first accepted request.

`--prompt` remains a compatibility path. Omitting it makes stdin the default,
which keeps the CLI composable in the style of a Unix filter.

The headless adapter uses an explicit minimal budget profile: 32k context
tokens, 256 KiB prompt input, eight model calls per accepted turn, and eight
tool calls per model response. The broader product executor retains its
existing compatibility defaults until its policy is migrated separately.

## Component classification

Every module on this map has one startup classification. `baseline` means it
is linked or constructed on the accepted-turn path; `lazy` means it is
constructed only after input and only when the capability is requested;
`optional` means it is outside the default minimal build or feature set; and
`external` means the host, provider, model server, or Company OS owns its
lifecycle rather than the kernel.

| Module / capability | Classification | Activation rule | Current owner / evidence |
| --- | --- | --- | --- |
| argv parser and stdin/stdout adapter | baseline | process start; stdin frame is the first application input | `crates/hsm-agent-cli/src/bin/hsm_agent.rs` |
| `hsm-agent-core` lifecycle and typed events | baseline | after input acceptance; runtime-neutral channels, cancellation, and an injected two-operation runtime seam | `crates/hsm-agent-core`; normal dependency graph contains no Tokio |
| `hsm-agent-runtime` session projection | baseline | after input, for the accepted turn | `crates/hsm-agent-runtime` |
| bounded context and provider-neutral attempt types | baseline | after input, when executing a turn | `crates/hsm-agent-context`, `crates/hsm-agent-transport` |
| provider codecs and neutral streaming HTTP seam | lazy | selected adapter is constructed after input; provider JSON and SSE stay host-neutral | `crates/hsm-agent-provider-http`; `StreamingHttpTransport` accepts only owned Rust request/status/header/chunk values |
| native HTTP/TLS adapter | lazy | canonical native artifact selects `native-http`; socket I/O starts only on model demand | target-specific `ReqwestTransport`; CLI has no direct Reqwest dependency |
| hosted JavaScript Fetch adapter | optional | `wasm32-unknown-unknown` plus explicit `js-fetch`; delegates DNS, sockets, pooling, TLS, timeout, and streaming to `globalThis.fetch()` | `JsFetchTransport`; WASM graph gate rejects Reqwest, Hyper, native-tls, Rustls, OpenSSL, and socket2 |
| browser/Node Promise shell | optional | explicit `hsm-agent-web` build; session creation starts one browser-local kernel driver, then `prompt`, `nextEvent`, `result`, and `cancel` are demand-driven | live Node 22 Fetch gate proves streaming before EOF, `[DONE]` before EOF, bounds, timeout reconciliation, cancellation, and ordered terminal semantics; web WASM is 498,579 bytes |
| JavaScript runtime for hosted WASM | external | supplied by a browser or modern Node embedder | not installed or started by the harness; this profile is not the standalone native release |
| WASI HTTP adapter | optional | `wasm32-wasip2` plus explicit `wasi-http`; delegates networking and policy to the component host's standard WASI 0.2 outgoing-handler capability | live Wasmtime 41 gate; 130,755-byte probe component; graph contains no Reqwest, Hyper, TLS, OpenSSL, or socket2 |
| WASI component runtime | external | supplied by an embedder such as Wasmtime | no runtime is installed or started by the native harness |
| provider credentials | lazy | after input and only for a provider call | `hsm_agent` resolves `--api-key-env` after input |
| replay recording and override sidecar | lazy | only when `--replay-jsonl` is selected | `hsm-agent-cli` replay path |
| journal persistence | optional | constructed after input only when `--journal-path` is explicitly supplied | `hsm-agent-cli`; no journal is opened by default |
| event channel / serialization / full diagnostics | optional | direct core agents default to a channel-free no-op sink; payload factories are not invoked unless observation is active | `AgentBuilder::with_events`; `EventSink::emit_lazy`; compact headless payloads remain the CLI default |
| typed empty tool ABI | baseline | empty registry is constructed for every accepted provider turn | `hsm-agent-tools` defaults to no capability features; transport also sets `default-features = false` |
| code mode, tool search, web search, schema macros | optional | feature or explicit tool demand | `hsm-agent-tools` feature modules |
| lazy skill descriptors | optional | bounded descriptors are discovered without prompt bodies; the selected body alone is loaded on demand | `LazySkillCatalog`; learned `SkillBank` entries map stable IDs to selected principles |
| full SkillBank and skill filesystem | external | host-selected demand in the Company OS/research plane | kept out of the minimal baseline |
| MCP protocol and deferred catalog | optional | after policy authorization, argument validation, and an admitted receipt, the first valid explicit search starts one shared discovery flight | sans-I/O modules in `hsm-agent-tools`; `McpDiscovery` is dormant at Company OS session construction; transport is host-owned |
| Node MCP server | external | separately launched by the host | `services/company-os-mcp-server` |
| plugins / WASI runtime | optional | explicit capability-scoped activation; WASI is behind `wasi-plugins` and is absent from the default dependency graph | governed host dispatch, `hsm-extension-sdk`, `hsm-extension-wasi-runtime`; out-of-process hosts remain host-owned |
| telemetry, workspace, Company OS policy, Postgres, receipts | external | host policy or governed execution demand | Company OS / Console plane |
| local model weights | external | only when an embedder deliberately loads a model backend | local HTTP keeps the minimal process small; in-process weights do not |

The table is the current minimal map. The generated Company OS architecture
snapshot and its older measured counts are historical context for the product
plane; they are not evidence for this process's binary, RSS, startup, or
dependency budgets.

## P0–P7 delivery audit

This is the implementation status as of the current measurement snapshot in
`HSM_II_MINIMAL_RUNTIME_MEASUREMENTS.json`. `Complete` means the phase's code
and contracts are present; it does not turn an unavailable local platform
probe into evidence. The qualifications below remain release-visible.

| Phase | Status | Evidence / remaining work |
| --- | --- | --- |
| P0 map and budgets | complete | The minimal map is separate from Company OS and classifies every component. Reproducible commands record dependency, binary, source fingerprint, pygount LOC, stdin launch, and both pre-input and post-input/pre-provider RSS/thread evidence. Older generated counts are historical only. The dirty-tree artifact is not cryptographically build-attested, loader cache is uncontrolled, and Linux is the authoritative syscall-proof platform. |
| P1 tiny kernel path | complete | Native stdin/stdout binary, first-request acceptance without `--prompt`, post-input single-thread runtime, no Company OS/root dependency, provider-neutral core, and a Tokio-free normal core graph are proven. Lifecycle task/clock ownership sits behind `AgentRuntime`; transport retry timing still uses Tokio and is not claimed runtime-neutral. |
| P2 lazy startup | complete | Provider, TLS, journal, replay, tools, MCP, telemetry, and workspace work are deferred past input acceptance. Journaling is opt-in; the default event sink is channel-free and payload-lazy. Cold-start/RSS/thread regression gates pass locally. Strict marker-bounded filesystem/network syscall enforcement runs under Linux `strace`; macOS reports the probe unavailable and makes no syscall-pass claim. |
| P3 provider adapters | complete | Stable `Model`, replay, generic codec HTTP, OpenAI-compatible, Anthropic, and keyless local HTTP adapters share one bounded HTTP module. The neutral streaming seam has native Reqwest, hosted-JS Fetch, and standard WASI 0.2 HTTP adapters; hosted graphs contain no native socket/TLS stack. Live Node and Wasmtime gates cross real host HTTP boundaries. Provider-neutral SSE events stream text, fragmented tool calls, usage, and completion before host EOF. Ambiguous delivery remains fail-closed under `ReconcileOnly` and is never blindly retried. |
| P4 tools and skills | complete | The crate defaults to the minimal tool ABI; code/search/web/MCP/schema are explicit features. `LazySkillCatalog` loads bounded descriptors and only the selected body, while learned SkillBank IDs resolve to selected principles. The full SkillBank remains in Company OS/research. |
| P5 lazy MCP | complete | Protocol logic is sans-I/O, catalogs are deferred, configured discovery is dormant at session construction, and one shared MCP startup flight occurs only after an explicitly admitted valid search. Selected tools must be activated before calls; the Node server remains outside the default installation. The focused tools suite passes; the monolithic root test binary could not be linked locally because the shared volume exhausted disk. |
| P6 plugins | complete | The SDK and host dispatch are capability-scoped; public dispatch requires exact-scope tokens. WASI is an optional feature absent from the default graph. Governed effects retain input digests, receipts, policy authorization, verification, and reconciliation, and lifecycle/host operations revalidate authority. |
| P7 binaries | complete | `hsm_agent` is the canonical minimal release and installer target for four native macOS/Linux archives with checksums and provenance. Company OS, console, eval, research, and operational binaries remain separate. The nine-family catalog exactly matches current Cargo metadata; aliases remain until their dependency and behavior retirement gates pass. |

## Runtime profiles

The default distribution should be one native executable. That does not mean
every capability is statically linked into it:

| Profile | Baseline contents | Startup behavior |
| --- | --- | --- |
| Minimal | kernel, session, stdin/stdout, replay or one provider adapter | no I/O before input |
| Hosted browser/Node WASM | kernel, Promise/event shell, provider codecs, and `js-fetch`; HTTP/TLS owned by the existing JS host | 498,579-byte web module in the current gate; no native socket/TLS stack; requires an external JS runtime |
| WASI component | provider-neutral transport plus `wasi-http`; networking owned by the component host | 130,755-byte live probe; requires an external WASI 0.2 runtime |
| Governed Company OS | minimal path plus host policy, journals, tools, and receipts | host-controlled lazy adapters |
| Extended | MCP, skills, WASI/plugins, search, code mode | opt-in or external process |
| Embedded local model | native model backend and model weights | separate memory budget |

Local inference through Ollama, llama-server, or another local HTTP endpoint
can preserve the minimal baseline. Loading model weights inside the process
cannot: model memory is necessarily much larger than single-digit megabytes.

## Extension seams

The kernel consumes neutral interfaces:

- `Model` / provider adapter: provider-neutral attempt, response, usage,
  deadline, and reconciliation status; built-in OpenAI-compatible, Anthropic,
  local HTTP, replay, and embedder-supplied generic codecs sit behind it;
- tool ABI: definition, capability set, invocation, result, and receipt;
- skill descriptor: bounded metadata and prompt fragment loaded on demand;
- MCP adapter: deferred discovery and selected-tool activation;
- plugin host: explicit capabilities, input digest, effect class, receipt, and
  reconciliation status;
- event sink: compact metadata by default and full payloads only in diagnostics.

Provider-specific JSON, MCP handshakes, embeddings, Prolog applicability,
Wasmtime, and Company OS policy belong behind those seams.

## Measurement gates

The target gates are measured separately from the complete Company OS process:

- first-input acceptance p95: 20 ms or less on the reference host;
- application filesystem/network activity before acceptance: zero;
- default process threads before inference: one;
- resident-set baseline before the first provider call: single-digit MiB;
- event allocations with the event sink disabled: zero;
- stripped minimal executable: approximately 2 MiB for the kernel-only profile;
- stripped default executable: approximately 8–12 MiB, subject to TLS/provider
  adapter measurement.

RSS, private memory, binary size, and syscall measurements must be recorded by
profile. They must not be inferred from the Company Console debug binary or
from a release build that includes the root `hyper-stigmergy` crate.

The reproducible measurement entrypoint is:

```text
HSM_AGENT_STARTUP_TRACE=1 bash scripts/hsm-agent-minimal-measure.sh target/release/hsm_agent
```

It reports the Cargo dependency tree, separate release/optional pygount
profiles, stripped binary size and digest, source fingerprint, self-verified
pre-input and post-input/pre-provider PID/RSS/thread samples, and fresh-process
stdin launch-to-acceptance latency. On macOS it also attempts a read-only `dtruss` probe;
if the operating system denies syscall tracing, the output records that
limitation instead of manufacturing a zero-syscall result.

The committed snapshot is current only when regenerated by that command. Any
older generated map, hand-copied LOC total, or unverified count is labelled
historical and cannot satisfy a release gate.

## Current proof snapshot

On 2026-08-20, the stripped arm64 macOS `hsm_agent` measured 3,853,664 bytes
with SHA-256 `7b6358cc03048787066e3b03f428eec2df85e644fb5db086bcbc61b695f0dd26`.
The binary's own readiness markers verified the exact sampled process at both
barriers: 6,384 KiB RSS and one thread before input, then 6,416 KiB and one
thread after input acceptance but before provider/runtime setup. Five fresh
processes measured 4.268 ms p95 from launch to accepted stdin input with an
uncontrolled loader cache. The older 1,488 KiB record is invalid historical
evidence because it sampled the shell blocked before `exec`. The release-source
profile is 5,956 Rust code lines; the optional hosted Fetch adapter adds 257,
and optional tool feature modules add 2,400. The
minimal gate passed stdin ordering, dependency isolation, lazy event payloads,
compact output, and opt-in journaling. Provider, TLS, tool, MCP, plugin, and
model peaks remain separate budgets, and no syscall pass is claimed on this
macOS host.
