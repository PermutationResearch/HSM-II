# Current native Pi Durable / OptChat connection audit

Read-only inspection of the current desktop source and frozen C7 tree
`586a7c7c5b53ca9ec3781624b30b68c831702a0e`. Exact inspected file hashes are in
`native-optchat-source-hashes.json`. No model call, host launch or UI automation
was run for this audit.

The durable backend exists in the original shared source, but **native chat
does not call it**. The candidate has an older five-file terminal package at
that location (`.gitignore`, README, lock, main and package manifest), without
the current shared runtime, memory and HTTP modules. That older sketch defaults
to `./companyos.sqlite` and installs no OptChat memory extension; it should not
be launched with that default during QA. Its directory/manifest
existence does not establish the current backend's packaging. `crates/engine/src/registry.rs:108` constructs production
provider slots via `AcpHarness::governed`. The default Company OS slot executes
through OMP; Pi remains a governed ACP slot. Native Pi JSONL RPC code also exists
for direct development/tests, but that does not connect to Pi Durable or OptChat.

The C7 broker's Pi wrapper uses `--no-extensions`, loading only the pinned Pi MCP
adapter and Company OS governance extension, with a durable provider transcript
file. OMP uses `--no-extensions` plus Company OS governance; its TUI adds run
evidence. Neither loads an OptChat extension or invokes `companyos-durable`.
Persistent native provider transcripts and successful Pi ACP session resume are
useful persistence evidence, but they are not OptChat summary-tree memory.

The current original-source durable package has standalone terminal and HTTP seams:
`services/companyos-durable/openRuntime` supplies `submit`, `status`, `view` and
owned close/recovery. `server.mjs` binds a bearer-protected loopback host
configured by `COMPANYOS_HTTP_PORT`/`COMPANYOS_HTTP_TOKEN` (default port 8787).
`POST /chat` requires content and stable requestId and returns the settled final
answer as one JSON response. There is no ACP endpoint, no content-delta/SSE route,
and no native harness URL/config setting pointing to this host. The memory
`onEvent` hook is for memory operations; it is not an HTTP generation stream.

The standalone Node host currently registers OpenRouter, DeepSeek and OpenAI
API providers. It does not wire the desktop's Codex subscription provider or
its server-issued run grant/tool policy. It installs upstream CodingTools;
calling this host directly is not equivalent to the existing governed desktop
provider boundary. No current `tools/omp-optchat` extension directory exists in
either inspected source or candidate.

Observable limitation: native Pi/OMP/Company OS chats can exercise current UI,
SVG/OpenUI and provider transcript persistence, but a native OptChat memory
claim cannot be verified because those requests never reach the durable runtime.
Standalone synthetic SVG persistence/memory replay tests do not close this gap.

The minimal concrete next step after native core QA is to review/freeze the
current original-source shared runtime and add a scoped governed ACP
adapter backed by the existing `openRuntime` public seam, registered through the
existing broker/production harness route. It must map room/session identity and
stable request IDs, preserve the admitted model/principal/tool policy and
Company OS MCP boundary, and expose actual generation content deltas for the
existing incremental SVG renderer. A terminal command or the current final-JSON
HTTP host alone cannot serve the native ACP protocol. Verify that adapter first
with a fake model and the real durable runtime (two turns/restart, tools and
partial SVG), then select one supported real API model for native QA. No
speculative adapter or runtime change was made during this inspection.
