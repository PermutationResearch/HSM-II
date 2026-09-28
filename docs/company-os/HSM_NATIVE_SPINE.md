# HSM-II Native Spine

HSM-II Company OS owns the native operating spine. Hermes-style assets remain
useful, but they are compatibility inputs and adapter targets, not the product
standard.

## Implementation Status

The native-spine contracts are implemented in the Company OS Rust API. Hermes
remains a compatibility identity and `SKILL.md` import source; it is not the
runtime or product authority.

## 1. HSM Native Worker

The built-in worker owns planning, tool calls, finalization, receipts,
governance, run events, and eval traces.

- Operator-facing name: `hsm_native_worker`.
- Compatible backend aliases: `company_react_worker`, `native`, `react`, `hermes`, and historical `native_hermes`.
- New records use `hsm_native_worker`; `native_hermes` remains readable for existing runs and tests.
- Default endpoint: `POST /api/company/tasks/:task_id/execute-worker`.
- New execution envelopes use
  `company_os.native_worker_execution_envelope.v2` with an effective-prompt
  receipt; version 1 remains readable for already-running work.
- A successful run requires a successful `finalize_response` tool receipt.
- Terminal settlement locks the task and rechecks `requires_human`. A gate
  raised during execution converts attempted success to `waiting`, preserves
  the task as in progress, and releases the worker checkout.

Migration rule: do not delete or rewrite `native_hermes` data. New surfaces and
new records use `hsm_native_worker`; the compatibility decoder accepts the old
token only when reading or resuming historical work.

## 2. HSM Memory Engine

Memory is the crown jewel and is treated as product infrastructure:

- shared company memory and agent-private memory;
- document sources, parsed chunks, workspace artifacts, and web ingests;
- graph edges, entity links, supersession chains, and canonical promotion state;
- provenance, written-by identity, policy version, retention, and deletion
  receipts;
- embeddings, hybrid retrieval, reranking, supporting chunks, and citations.

Primary implementation seams:

- `src/company_os/company_memory.rs`
- `src/company_os/company_memory_hybrid.rs`
- `src/company_os/memory_engine.rs`
- `src/tools/company_os_tools.rs` for `company_memory_search` and
  `company_memory_append`

Design rule: external memory formats may import into this engine, but live
Company OS reasoning should cite Company OS memory IDs, artifact IDs, chunks,
edges, or source URLs with provenance.

Hybrid memory queries now return an `evidence` array beside ordered entries.
Each evidence row includes a stable `[memory:<uuid>]` token, fused and
per-channel scores, matched retrieval channels, supporting chunks and source
labels, supersession lineage, and latest-version state. The
`company_memory_search` tool requires consumers to use the exact returned token
for grounded claims.

## 3. HSM Skill Format

The canonical skill contract is `company_skills`, backed by the Company OS
ledger. On-disk `SKILL.md` remains the human-friendly and portable artifact
format, but HSM semantics are stricter than generic Markdown instructions.

Each canonical company skill defines:

- metadata: slug, name, description, version, source, provenance, owner;
- permissions: allowed tools, connector scopes, filesystem/network class;
- runtime requirements: required tools, model/worker assumptions, execution
  mode, workspace inputs;
- expected artifacts: files, receipts, run events, memory writes, citations;
- governance class: read-only, mutating, external-side-effect, or human-gated;
- eval fixtures: prompts, acceptance checks, adversarial cases, replay traces;
- promotion evidence: reviewer, trace IDs, gate verdicts, regression command.

Hermes, AgentSkills, Codex, Claude, OpenClaw, and local repo skills are import/export
formats. They can populate `company_skills`, but the promoted row and its
evidence are the live Company OS standard.

Implemented surfaces:

- migration: `20260811020000__hsm_company_skill_contract.sql`;
- `GET /api/company/company-skills/contract` for schema discovery;
- `GET /api/company/companies/:company_id/company-skills` for canonical rows;
- `POST /api/company/companies/:company_id/company-skills/validate` for
  validation without persistence;
- `PUT /api/company/companies/:company_id/company-skills` for governed,
  receipt-backed upsert.

Legacy and Hermes rows migrate as `imported`. A row is a runtime standard only
when `lifecycle=promoted` and permissions, required tools, expected artifacts,
eval fixtures, promotion evidence, and a content digest are all present.

## 4. HSM Adapter Layer

External workers plug in through a Company OS adapter protocol. An adapter must
answer:

- capabilities: tools, models, filesystem, browser, MCP, document, and gateway
  features;
- required permissions: credentials, scopes, local process access, network
  destinations, and human approval requirements;
- execution mode: in-process, webhook, bridged, vendor CLI, MCP, or browser
  (remote-daemon execution is retired; daemons are presence-only);
- transcript contract: streamed events, final response, tool calls, reviewer
  notes, and recovery state;
- artifacts and receipts: files, cost/usage, policy decisions, side effects,
  run-event IDs, and provenance.

Existing seam: `src/company_os/external_adapter.rs`.

The HSM-owned manifest is implemented in
`src/company_os/adapter_protocol.rs` and exposed at:

- `GET /api/company/adapters`;
- `GET /api/company/adapters/:adapter_id`.

The catalog covers the HSM native worker, external webhooks, Codex, Claude
Code, Gemini, OpenCode, OpenClaw 2.0, MCP, and browser workers. Every manifest uses the same
capability, permission, execution-mode, transcript, artifact, and receipt
contract. Transport-specific runtimes remain adapters behind that contract.

Codex, Claude Code, Gemini, OpenCode, and OpenClaw 2.0 are admitted through the same
`vendor_cli` lane and typed frame protocol. Runtime admission validates the
manifest before launch. The manifest intentionally does not advertise durable
patch/file/usage artifacts for these CLIs until host-side artifact correlation
exists. Browser defaults to explicit session IDs so concurrent Company OS runs
cannot reuse a process-global session; legacy reuse is opt-in only.

The Browserbase lane can consume page-provided WebMCP tools with
`browser_webmcp_list_tools` and `browser_webmcp_call_tool`. Both require the
explicit browser `session_id`, and discovery is feature-detected against the
active page's WebMCP agent bridge. Page tool names, descriptions, and schemas
are untrusted input. Calls remain classified as external mutations and pass
through normal ToolRegistry policy and approval handling, regardless of
page-declared annotations. WebMCP runs in the page's browser context; it does
not replace the backend MCP connector registry.

## 5. HSM Gateway

Telegram, Discord, Slack, email, browser, web chat, and future presence
surfaces enter as Company OS-governed events:

- inbound messages become tasks, task comments, thread events, or wake events;
- outbound messages and side effects pass through policy, credentials, and
  receipts;
- gateway identity maps to Company OS principals and agents;
- message transcripts are artifacts or run events, not hidden side channels.

Design rule: gateways transport intent; Company OS owns authority.

Implemented surfaces:

- `GET /api/company/gateway/contract`;
- `POST /api/company/companies/:company_id/gateway/inbound`;
- `GET|POST /api/company/companies/:company_id/gateway/outbox`;
- `POST /api/company/companies/:company_id/gateway/outbox/:outbox_id/claim`;
- `POST /api/company/companies/:company_id/gateway/outbox/:outbox_id/complete`.

Inbound delivery is deterministically idempotent and serialized across
concurrent first-message/thread races. It creates or reuses a Company OS task
and gateway thread, then appends an immutable event and governance receipt.
Outbound delivery fails closed unless an active connector has
`policy.outbound_enabled=true`; its durable lifecycle is
`queued -> claimed -> delivered|failed`, with claim tokens, transcript and
artifact evidence, immutable events, and governance receipts. Queue callers
provide an idempotency key; retries for the same tenant and destination reuse
the original outbox item. Platform SDKs only transport bytes and complete
claimed outbox work.

The real transport worker lives in
`services/company-os-gateway-transports`. It verifies Telegram webhook secret
tokens, Slack timestamped HMAC signatures, and Discord Ed25519 interaction
signatures before calling governed ingress. It sends claimed rows through the
Telegram Bot API, Slack `chat.postMessage`, and Discord channel-message API,
then completes each row with a transcript or failure receipt. Credentials are
loaded from a mode-`0600` binding file and are never accepted in argv.

Normal Discord message events still require a Gateway-intents bridge; the HTTP
transport implements interactions. Claims have five-minute leases and
transient failures use bounded, receipt-backed retries. Company OS vault
resolution for transport credentials remains an explicit parity ledger blocker,
not an implied capability.

Verification:

- `npm --prefix services/company-os-gateway-transports test`;
- `bash scripts/company-os-gateway-postgres-schema-e2e.sh`;
- `node scripts/hermes-hsm-parity-audit.mjs`.
