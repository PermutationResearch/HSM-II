# How the living world, OptChat, Pi Durable and Zeron fit together

Status: written as a plan on 2026-10-07; status refreshed 2026-10-15. The
living world (`living-world` feature, in `full`) and Pi Durable
(`services/companyos-pi-durable`) are both on `main`. Server-side, steps 1, 2
and 4–7 below are built. The Zeron panel (step 3) lives outside this repository
(`artifacts/world-repair/native-desktop.patch` is the in-repo trace). Pi Durable
has never been deployed, and no live end-to-end repair cycle has been recorded.
Companion to [LIVING_WORLD.md](LIVING_WORLD.md) and
[PI_DURABLE_OBJECT.md](PI_DURABLE_OBJECT.md).

## Three things change, at three layers

"The product builds the product from the product" happens at three layers.
They share one rule (a model proposes, a person decides, the artifact is
digest-pinned, sandboxed and can be rolled back) but they are different
artifacts and must stay separate.

| Layer | What changes | Where it runs | Who decides | State |
|---|---|---|---|---|
| **Company application** | World definitions (small Lisp functions) and world state | Company OS host, `crates/company-os-world` kernel, Postgres | Owner/admin human; second person for state-writing human proposals | On `main` (`living-world` feature) |
| **The agent itself** | A Pi Durable agent's prompt section and `ext_*` extension tools | Cloudflare Durable Object, Worker Loader isolate (no bindings, no network) | Separate human, one-shot approval bound to the artifact digest | On `main`, never deployed |
| **The platform's source** | Company OS Rust/TypeScript | Git, CI, releases | Code review | Not built in-product |

Do not route one through another: a world definition is not a Pi Durable
extension, and a self-update cannot add world definitions. Both reach Company
OS only through governed calls.

## The memory layer: OptChat, three implementations

OptChat (Victor Taelin's design: append-only log, binary summary tree,
byte-budgeted view with `zoom`/`date`, a fresh context every turn) exists in
three places:

| Implementation | Where | Summaries | Unit | Governed? |
|---|---|---|---|---|
| Rust server chats and rooms | `chat_memory.rs`, `chat_memory_store.rs` (`conversation_memory_*`) | Model-written, OptChat (stored tag `optchat-v1`) | Message | Yes, Postgres authority |
| Local terminal sketch (reference) | `services/companyos-durable`, `~/.hsmii/company-os/pi-durable/sessions/<s>/companyos.sqlite` | Model-written, `optchat-binary-v1` | Message | No |
| Pi Durable DO | `services/companyos-pi-durable/src/optchat` | Model-written, `optchat-binary-v1` | Message | Every effect through run-grant authorize/settle |

The legacy companion index (`chat_history.rs`, `summary_tree.rs`,
`chat_thread_summary_nodes`, extractive, per turn) still exists for the
companion-history `expand`/zoom operations; the model never sees it. See
[optchat.v1.json](optchat.v1.json) for the contract the three OptChat ports
share.

The world needs one thing from memory: **agents should remember what the world
holds and why.** Project the world ledger into each OptChat log as a new
message kind (`world`), keyed by `company_world_events.id` so the projection is
idempotent, exactly the way the sketch projects its transcript with a cursor
committed in the same transaction. Postgres stays the authority; the log is a
view an agent can zoom into ("why does `record-sale!` reject negative
amounts?" → the repair event and its failing args).

## Where people meet it

| Surface | Principal | How a turn runs | World today |
|---|---|---|---|
| Console (`/workspace/world`) | Human membership (cookie) | Server `execute-worker` | Built: ask, decide, run, repair, roll back, retire |
| Zeron desktop | Human membership, device key in Keychain | Local harness (Company OS, Codex, Claude Code, Pi, OMP) over ACP, admitted with `agent-runs` and a signed run-capability grant; tools via the `company-os-provider-broker --mcp` sidecar | Nothing yet |
| Zeron Bots 1:1 | Same human; the bot is a persona prefix (`BotChatSeed::fold_into`) | Same local harness | Nothing yet |
| Terminal durable chat | None (sketch) | Local Pi harness | Nothing |
| Pi Durable DO | Signed run grant bound by an operator | In the Durable Object | Nothing yet |
| External agents (Claude Code, Codex) | Their MCP principal | Their own | Built: `company_os_world_*` MCP tools |

## The flow on Zeron, end to end

```text
person taps a bot in Zeron ─ "keep a running total of sales per region"
   │
   ├─▶ POST /world/requests (human principal)            [route built]
   │      └─ task with step_policy = exactly the world tools
   │
   ├─▶ admit local run with that task_id                  [seam: admit_provider_runtime_with_options(task_id)]
   │      └─ run grant now carries company_world_* tools  [seam: grant derives from task step_policy]
   │      └─ broker --mcp exposes company_os_world_*      [seam: broker tool list]
   │
   ├─▶ bot (local model) inspects, proposes with examples [built server-side]
   │
   ├─▶ owner sees proposal in Zeron World panel ──▶ Accept [seam: desktop decision, see Decision 1]
   │
   ├─▶ anyone presses Run, or a bot calls it              [route built; no model, plain HTTP]
   │
   └─▶ failure ─▶ "Ask to repair" ─▶ same request path    [built in Console; seam in Zeron]

memory: every step above lands in company_world_events ─▶ projected into OptChat logs (kind "world")
cloud: a Pi Durable "world steward" watches call_failed events and proposes repairs under its own grant
```

One attribution caveat from the desktop audit: a Zeron bot reply is the
person's governed run role-playing the bot, not a company agent. So a proposal
from a bot chat is a **human** proposal. That is safe (the world's
second-person rule applies to state-writing human proposals) but it means the
owner cannot accept their own bot's state-writing proposal alone.

## Work to make it real, in order

1. **Land the living world.** Done: on `main` behind `living-world`. Host tests
   are `tests/world_grants_http.rs` and `tests/world_grants_http/`; route
   existence is in `tests/company_os_routes.rs`.
2. **Expose world tools to local runs.** Add `company_os_world_*` to the
   provider broker's `--mcp` tool set and confirm that a run admitted with a
   world-request `task_id` gets a grant whose tools include them. Without
   this, no Zeron chat can propose.
3. **Zeron World panel** (`external/company-os-desktop`):
   - RPC methods in `crates/rpc/src/lib.rs`: `ReadCompanyWorld`,
     `ReadCompanyWorldVersions`, `ReadCompanyWorldEvents`, `ReadCompanyWorldState`,
     `CallCompanyWorld`, `RequestCompanyWorldCapability`, and, if Decision 1
     allows it, `DecideCompanyWorldDefinition`.
   - Engine: allow-list and `match` in `crates/engine/src/company_surfaces.rs`,
     reusing `get()` and `post_company_json()` (renewal, idempotency).
   - UI: `crates/ui/src/company/world.rs` modelled on the Skills/Connectors
     pages, plus `Route::World` / `NavEntry::World` / sidebar row / outlet in
     `shell.rs`.
4. **Ask from a bot chat.** A composer action in Bots 1:1 that posts
   `/world/requests` and admits the run with the returned `task_id`.
5. **OptChat projection.** Add the `world` kind to the Pi Durable memory and to
   the terminal sketch; project ledger events idempotently.
6. **Pi Durable world steward.** Built, as an observer. The DO's `core`
   extension has `world_inspect`, `world_history`, `world_propose` and
   `world_call` through `companyTool()` (authorize → call → settle). The
   language guide comes from
   `world_inspect include_guide=true`. Repairs go through `world_propose` with
   `repairs_version_id`. The steward's alarm pages `GET …/world/projection`
   into memory and never queues repair turns: repair work arrives only through
   admitted `/wake` runs. It still cannot accept anything.
7. **One OptChat schema.** Settled as [`optchat.v1.json`](optchat.v1.json):
   `optchat-binary-v1`, its message kinds (including `world`), limits, line
   format, placeholder and the `world:<event id>` projection key. Both agent
   memories carry a conformance test that reads it, so they cannot drift. The
   Rust `chat_thread_summary_nodes` tree stays what it is: the server
   transcript index (extractive, per turn), documented as not OptChat; moving
   it to `optchat-binary-v1` needs server-side model compaction and is not
   done.

## Decisions you need to make

1. **Can Zeron accept world proposals?** The desktop already decides workflow
   approvals from native UI (digest-bound request, armed two-step confirm,
   server `can_decide`), even though DESKTOP_APP.md says approvals are never
   granted in the desktop. Either follow that precedent for world decisions
   (the world routes already require an owner/admin human membership, which the
   desktop's device principal is), or deep-link to `/workspace/world` the way
   tool approvals deep-link to `/workspace/governance`. Recommendation: follow
   the workflow-approval precedent and fix DESKTOP_APP.md, because a person
   building in the product should not have to leave it to decide.
2. **How do local runs get world tools?** Per request (the task's
   `step_policy`, narrow, built) or company-wide (a runtime-policy delta).
   Recommendation: per request first; company-wide only for a steward agent.
3. **Does Pi Durable merge before or after the world?** It is independent and
   unmerged; the world steward (step 6) needs both. Recommendation: land the
   world first, then Pi Durable with the steward as its first real job, since
   it has never touched a real model or host.

## Evidence

- Living world: `feat/living-world` (worktree `/Volumes/HSMAuditBuildCache/wt-living-world`).
- Pi Durable: `feat/pi-durable-object`, `services/companyos-pi-durable/src/{agent,company-os,self-update}.ts`, `src/optchat/{memory,compactor}.ts`.
- Terminal sketch: `services/companyos-durable/{storage,session,memory,memory-extension}.mjs`, `docs/company-os/DURABLE_SESSION_HISTORY.md`.
- Zeron: `external/company-os-desktop` — `crates/engine/src/company_surfaces.rs` (client, allow-list, workflow decisions ~2396), `crates/harness/src/company_auth.rs` (device principal, run admission 855-1010), `crates/ui/src/company/agent_groups.rs` (Bots 1:1, 45-88), `crates/ui/src/shell.rs` (routes and nav), `crates/ui/src/workflow_story/surfaces.rs` (untracked).

## Tiered execution policy and the Pi Durable boundary

Pi Durable remains the agent runtime. OptChat supplies its durable memory and
turn context; it does not authorize writes. Company OS owns the definitions,
world state, authorization decisions and receipts. A Zeron chat reaches this
server through its governed provider broker, while the Pi Durable object uses
its signed run grant and authenticated company-agent principal. Those outer
grants and the world's standing grants are separate checks; both must allow
the call. A Zeron persona running under a human device token is not implicitly
a company agent and cannot borrow a company-agent standing grant.

The world call boundary is being extended to permit read-only calls and
simulations automatically, scoped routine writes under human-issued standing
grants, and an exact one-use approval otherwise. Standing authority must bind
the company, authenticated agent, accepted definition versions, state-key
scope, expiry, and call/write budgets. Changing a definition invalidates the
old authority. Agents cannot issue or expand grants. World state undo requires
recorded before/after values and must refuse to overwrite subsequent changes.

The native Zeron experience still needs controls for reviewing definitions,
issuing/revoking grants, showing remaining budgets, handling approval requests,
and undoing eligible calls. The existing Console World page is the reference
for definitions and history; server routes alone do not constitute a shipped
desktop interface. No runtime replacement or deployment is implied.

For example, an agent may calculate overdue invoices without approval, update
`invoice-review/` records within a bounded grant, and request approval when it
tries another namespace or exhausts the grant. Sending mail or paying invoices
requires separately governed external connectors: the world kernel has no
network or external I/O. World events project back into OptChat as context;
Postgres remains authoritative.

## Preserving memory and the model's prompt cache

Pi Durable keeps running with OptChat memory. The object's SQLite log, summary
tree and selected view survive restarts; its frozen `turn_view` keeps context
stable during a turn. Provider caching additionally requires an identical
request prefix, compatible model/account and an unexpired entry. It is separate
from both durable history and Company OS write authority.

The current implementation only partially follows the latest Taelin cache
design. The [cache review](OPTCHAT_CACHE.md) explains the implemented persistence,
the terminal sketch's restart limitation, and the outstanding merge batching,
merge-order, shared compaction-prefix and cache-marking gaps. No measured
Company OS cache hit percentage is established by this review.
