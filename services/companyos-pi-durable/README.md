# companyos-pi-durable

A Pi Durable agent that lives in a Cloudflare Durable Object. It keeps its
memory as an OptChat log and summary tree in the object's SQLite, uses Company
OS as its tool and governance plane, and can propose changes to itself. A
change takes effect only after a human approves it in Company OS.

**Status: MVP, local only.** Everything below runs and is tested in local
`workerd` through the Cloudflare Vitest plugin. Nothing has been deployed to
Cloudflare: this lane had no account access. No real model or real Company OS
host was called; tests use pi-ai's `faux` provider and a fake Company OS.

## What it is

| Piece | Where | What it does |
|---|---|---|
| Worker | `src/index.ts` | HTTP surface. It requires the operator bearer token and maps each agent name to exactly one Durable Object. |
| `PiAgent` Durable Object | `src/agent.ts` | One per agent or session. It hosts a [Pi Durable](https://www.npmjs.com/package/@earendil-works/pi-durable) harness. The loop is model call, then tool calls, then results, with every step committed before it is shown. |
| Pi Durable storage | `src/do-sqlite.ts` | Facade that stores Pi Durable's transcript, tasks and checkpoints in Durable Object SQLite. It passes Pi Durable's own storage conformance suite. |
| OptChat memory | `src/optchat/` | Append-only message log, binary summary tree, byte-budgeted view, `zoom` and `date` tools, and the compactor. |
| Model seam | `src/models.ts` | pi-ai models. The Anthropic provider reads only `ANTHROPIC_API_KEY` or `ANTHROPIC_AUTH_TOKEN` from Worker secrets. `faux` is for local runs and tests. |
| Company OS plane | `src/company-os.ts` | Signed run grant, then `capability-actions/authorize`, then the bound route call, then `settle`. |
| Self-update | `src/self-update.ts` | Versioned, digested artifacts; a human approval gate; Worker Loader sandbox; rollback. |

### How a turn works

1. `POST /agents/:name/chat {text}` reaches the agent's Durable Object.
2. New Pi Durable transcript entries are projected into the OptChat log.
   - Kinds: `user`, `talk`, `tool`, `echo`. World events are projected as the kind `world` (see [Living world](#living-world)).
   - Projection is idempotent: entry ids are the source keys.
   - Model thoughts are never logged.
3. The compactor builds every summary the view still needs. If it cannot,
   because the model is failing, the message waits in the inbox and an alarm
   retries every 10 s. A turn never starts on cut or unsummarized text
   (OptChat §6).
4. The agent renders the view and starts a fresh context: a Pi Durable
   `reset`, then the input. A `beforeRequest` hook prepends the view to the
   run's first user message. The model therefore sees
   `[system][view][new message]` and nothing carried over from earlier turns.
5. Tool calls run as durable Pi Durable tasks. If the instance dies mid-call,
   the alarm calls `harness.resume()`. An interrupted non-replayable tool,
   such as any Company OS effect, returns an `interrupted` error to the model
   rather than running twice.
6. After the turn, the new entries are logged and an alarm summarizes them in
   the background.

A message sent while a turn runs is delivered to that turn between tool calls
(Pi Durable `steer`).

## OptChat memory

This follows the [OptChat spec](https://gist.github.com/VictorTaelin/91837951a5ce5b38f341ec1ba1df6449).
Deviations are noted inline.

- **Log** (`optchat_messages`): every message is kept forever, verbatim.
  - SQLite triggers make it dense and append-only: `UPDATE` and `DELETE` abort.
  - Tool results are capped at 30,000 characters, keeping the head and tail.
- **Tree** (`optchat_nodes`): node `(l, i)` covers messages `[i·2^l, (i+1)·2^l)`.
  - It is purely binary: a node can only be inserted when its sources exist, and nodes are immutable (both enforced by triggers).
  - A short message is its own level-0 line, verbatim, with no model call. The same holds for two children that fit together.
- **Compactor** (`pump`): level 0 advances strictly in order, while merges of finished parts run alongside, up to 8 at a time.
  - Each call gets the current view up to the node as context, with no ids, plus a scale line.
  - Over-limit replies are sent back "cut at the limit" in the same conversation for up to 5 tries; the shortest try is kept.
  - A failed node is retried after 10 s with no exponential backoff, and only its first failure is reported.
  - The compactor prompt is written for this package from the spec's priorities; it is not the gist's text.
- **View** (`optchat_view`): a list of nodes that tiles `[0, T)`. It only appends, and merges the most due adjacent pair whose parent exists. It never splits.
  - Deviation: the view is persisted in SQLite rather than refolded from message 0 on every load. A hibernated Durable Object wakes often, and a refold would read the whole log on each wake. Tests assert the persisted view's invariants: contiguous tiling, within budget when settled, no part ever split.
- **Recent turns:** the view never holds whole messages, including recent ones (OptChat §5.3 explains why). Recent messages are level-0 lines, verbatim when short, and the new message goes whole. Within a turn the agent sees its own tool loop verbatim, and `zoom(id, 1)` returns any message whole.
- **Tools:** `zoom(id, n)` and `date(id)`.

### Mapping to the Rust `chat_thread_summary_nodes`

The schema is kept compatible in spirit with `chat_thread_summary_nodes`. This
package does not depend on the Rust side.

| Rust (`migrations/20261004010000…`) | Here |
|---|---|
| `level` (1..32), span `2^level` turns | `level` (0..52), span `2^level` messages. Level 0 is one message, which Rust never stores. |
| `start_turn_seq`, `end_turn_seq` (1-based, inclusive) | `start_i`, `end_i` (0-based, end exclusive). Rust's start equals `start_i + 1` and Rust's end equals `end_i`. |
| `left_child_id`, `right_child_id` | Implicit: `(level-1, 2·idx)` and `(level-1, 2·idx+1)`. A trigger requires both. |
| `source_digest` (sha256 hex) | `source_digest` (sha256 hex of the exact source text) |
| `algorithm_version = 'extractive-pairwise-v1'` | `algorithm_version = 'optchat-binary-v1'`. Model-written summaries, not extractive. |
| Unit: one user+assistant turn | Unit: one message (`user`/`talk`/`tool`/`echo`/`note`/`world`) |

## Company OS governance

The agent acts for a company only under a signed Company OS run grant. The
operator binds it with `PUT /agents/:name/run-binding`, sending
`{company_id, run_id, payload, signature}`, the same fields as
`hsm.company_os.run_grant_file.v1`. Repeating the PUT renews the grant. A
binding cannot move an agent to another company.

The grant is stored only in the object's SQLite. It never reaches the model,
the OptChat log, status output or extension isolates.

Every Company OS tool call follows the contract of
`services/company-os-mcp-server/src/governed-mcp-call.ts` and
`src/company_os/run_capability_actions.rs`:

1. `POST /api/company/companies/:company/agent-runs/:run/capability-actions/authorize`
   with `kind: "mcp"`, the tool name, `targets: ["company:<id>"]`, a sha256 of
   the input, and a risk score (0 for reads, 0.7 for `company_os_call_tool`).
2. Only on `200 allow`, call the route with `x-hsm-run-capability-grant`,
   `-signature`, `x-hsm-run-action-id` and `x-hsm-run-tool-name`, plus an
   optional transport bearer (`COMPANY_OS_BEARER_TOKEN`).
3. `POST …/capability-actions/:action/settle` with `success` or `error` and a
   result digest.

The model sees the receipt id.

On `202 require_approval` nothing runs, and the model is told the approval
request id. The host answers a call outside the signed tool or risk ceiling
with `200 deny` plus an `approval_request_id` and a `decide_path` (the one-shot
doorbell); that is handled the same way, as a pause for a separate human, not
a refusal. After a human approves, the identical call consumes the one-shot
grant. On any other deny or response, nothing runs.

The agent's Company OS tools are `company_os_discover_tools`,
`company_os_describe_tool` and `company_os_call_tool`, plus the living-world
tools below. `company_os_call_tool` uses `dry_run: true` by default.

**The tool list follows the bound grant.** Before every turn the object decodes
the signed grant (base64url JSON claims) and offers a Company OS tool only when
the host could admit its route call (`grantAccess` in `src/company-os.ts`,
mirroring `src/company_os/run_capability_actions/mcp_transport.rs`):
`company_os_describe_tool` needs the task scope; every other route needs the
`company_os:tools` scope, which a human approval never adds. Under an ordinary
task grant only `company_os_describe_tool` is offered. A world-request grant
adds the tools scope and the world tools, so discover, the world tools and
`company_os_call_tool` are offered; `company_os_call_tool` is outside every
issued tool ceiling (and above the 0.65 risk ceiling), so each call asks a
human once. A call the grant cannot admit is refused locally without asking
anyone, and the world observer never asks a person to approve a read. With no
grant bound, the tools are offered and answer that Company OS is not
connected.

## Living world

The agent can work in the company's [living world](../../docs/company-os/LIVING_WORLD.md):
small checked function definitions and the data they keep. Every world call is
a governed Company OS call, exactly like the tools above (authorize, bound route
call, settle), under the same run grant.

| Tool | Authorize `tool_name` | Risk | Route |
|---|---|---|---|
| `world_inspect {include_guide?}` | `company_os_world_inspect` | 0 | `GET .../world`, plus `GET .../world/guide` when `include_guide` |
| `world_history {name, limit?}` | `company_os_world_history` | 0 | `GET .../world/definitions?name=`, `GET .../world/events?name=` |
| `world_propose {source, examples, intent?, repairs_version_id?, repair_of_error?}` | `company_os_world_propose` | 0.5 | `POST .../world/definitions` |
| `world_call {name, args?}` or `{expression}` | `company_os_world_call` | 0.5 | `POST .../world/calls` |

- The system prompt tells the agent to read `world_inspect` with `include_guide`
  before it proposes anything.
- A proposal that fails its checks (HTTP 422) comes back to the model as a
  result with the `check_report`, not as an error; the action settles as a
  success. Other HTTP failures are errors and settle as such.
- **Memory:** world ledger events become OptChat messages of kind `world`, one per
  event, keyed `world:<event id>`, so projection is idempotent. For example
  `world: accepted invoice-total v2 by alice` or
  `world: invoice-total call failed: division by zero (args [10,0])`. They are
  summarized, zoomable and survive compaction like any other message, and carry
  the event's own timestamp. Existing Durable Object databases are upgraded in
  place (the `kind` CHECK is rebuilt by copy, in one transaction, on first open).
- **World steward** (off by default). `PUT /agents/:name/world-steward {"enabled": true}`
  (operator token, like every route) turns on an alarm-driven sweep, one per
  `WORLD_STEWARD_INTERVAL_MS` (default 60000). Each sweep, when a run grant is
  bound: reads `GET .../world/events?limit=50` through the governed path (risk 0),
  projects the events into memory, and queues one inbox turn per new
  `call_failed` event asking the agent to inspect it and propose a repair with
  `repairs_version_id` and `repair_of_error`, including the failing args as an
  example. "New" means recorded after the steward was enabled and not queued
  before (`pi_world_failures`); at most 3 turns are queued per sweep and the
  rest wait for the next. A failure caused by the agent's own principal (the
  principal in the grant claims, the run id, or `run:<run id>`) is projected into
  memory but never queued, so the agent cannot loop on its own failures. Queued turns run through the normal inbox, so the
  turn drain merges several into one turn. Status shows
  `worldSteward {enabled, since, cursor, lastSweep, repairsQueued}`.
- **What it cannot do:** accept, reject, roll back or retire a definition. Those
  are human-only in Company OS and no tool here reaches them. A repair is only a
  proposal until a person accepts it. The steward only reads and queues turns; it
  never proposes or calls anything itself, and without a bound run grant it does
  nothing.

## "Can hack itself": approval-gated self-modification

The agent can propose a new version of itself with the
`self_update_propose` tool. Only operator (name-addressed) agents are offered
it: a version is activated through `POST /agents/:name/self-updates/:v/activate`,
which cannot address a company bot's object, so bots are not offered
self-update tools. A version has two parts:

- **Instructions:** a prompt section, at most 8,000 characters.
- **Extension:** an ES module, at most 64 KiB, that exports `tools` and
  `call(name, input)`.
  - It may define up to 16 tools.
  - Tool names must start with `ext_`, so an extension cannot shadow a core tool.
  - Each tool's parameters are a JSON schema of type `object`.

The lifecycle (`self_update_versions`, `self_update_events`):

1. **Stage.** The proposal is validated and digested
   (`sha256` of `{prompt, extension_source}`). The extension is loaded once in
   a sandbox to read and validate its manifest. The row is immutable: triggers
   block edits to its content and deletion. Every lifecycle event is
   append-only.
2. **Request approval.** The agent calls Company OS `authorize` with
   `kind: "file_write"`, `tool_name: "pi_durable_self_update"`,
   `targets: ["/pi-durable/<agent>/versions/<n>"]`,
   `command: "activate sha256:<digest>"` and `risk_score: 0.9`. Company OS
   records a pending native-action approval.
3. **Human decides** in Company OS. A separate human principal is required;
   Company OS refuses self-approval and model-driven deciders.
4. **Activate.** An operator calls
   `POST /agents/:name/self-updates/:n/activate`, which repeats the identical
   authorization. The version becomes active only when Company OS answers
   `allow` and that answer consumed a human approval (`one_shot` with
   `approval_request_id`). An `allow` without one is settled as an error and
   the version is rejected. Activation and the old version's supersession
   commit in one transaction, and the receipt is then settled.
5. **Run.** The new instructions become a prompt section. The extension tools
   run only in a [Worker Loader](https://developers.cloudflare.com/dynamic-workers/api-reference/)
   isolate with `env: {}` and `globalOutbound: null`: no bindings, no
   secrets, and any `fetch()` throws. Each call has a 10 s timeout and a
   30,000-character result cap.
6. **Roll back.** `POST /agents/:name/self-updates/rollback {to_version, reason}`
   restores the baseline (version 0) or any version that was approved and
   active before; nothing else can be restored. If the active extension stops
   loading, or its manifest no longer matches what was approved, it is marked
   `faulted` and the last good version is restored automatically.

### Threat model

| Threat | Mitigation |
|---|---|
| Prompt injection makes the agent propose malicious code | A proposal is inert. Activation needs a human approval of that exact digest, and the human sees the target and digest in Company OS. |
| A Company OS policy auto-allows the write | The agent requires an allow that consumed a human approval (`one_shot` and `approval_request_id`). Otherwise it refuses and settles the action as an error. |
| Approved code is later swapped | Artifacts are immutable, keyed by digest, and the isolate id is the digest. A changed manifest causes a fault and a rollback. |
| Extension exfiltrates secrets or calls out | The isolate has no `env` and `globalOutbound: null`. The run grant, API keys and operator token exist only in the parent object. |
| Extension shadows governance tools | Only `ext_*` names are accepted. Core tools, the governance plane and the activation path are in this package's deployed code, which only a human `wrangler deploy` changes. |
| Approved version misbehaves | Operator rollback to any previously approved version or the baseline. All events are append-only. |
| The prompt section grants itself authority | Authority lives in Company OS grants and approvals, not in the prompt. A prompt change cannot widen the signed tool ceiling. |

What this does **not** cover:

- The agent cannot redeploy the Worker itself. Changing the deployed code
  (`src/`) is a normal human code review plus `wrangler deploy`.
- A human approver can still approve bad code. Review the digest and source
  through `GET /agents/:name/self-updates/:n`.
- Resource limits inside an isolate are the platform's, plus the 10 s call
  timeout.

## How this maps to rea and OptChat

- **rea** ([morluto/rea](https://github.com/morluto/rea), MIT) is "Reverse
  Engineer Anything". It is a TypeScript MCP server and CLI for investigating
  software without its source (Hopper, Ghidra, native, .NET, browser). It is
  **not** a memory system, an agent runtime or a Durable Object design, and
  nothing here reuses its code. Two of its ideas carry over:
  - **Evidence records with digests:** compare our digested, immutable
    self-update artifacts and their events.
  - **Plan digest must match or it is stale:** compare our activation, which
    re-authorizes the exact digest.

  Native reverse-engineering work cannot run in a Durable Object; it would stay
  on a host and write results back.
- **OptChat** is the memory design described above.
- **Pi Durable** is the real `@earendil-works/pi-durable` library: durable
  conversations, tasks and checkpoints. Its portable SQLite core runs here on
  Durable Object SQLite.

## HTTP API

Every request needs `Authorization: Bearer $OPERATOR_TOKEN`. The token must be
at least 32 characters; when it is missing or shorter, every request gets 401.

| Method and path | Purpose |
|---|---|
| `POST /agents/:name/chat` `{text, requestId?}` | Run a turn. Returns `answered`, `steered`, `queued`, `running`, `waiting_for_memory` or `unanswered`. |
| `GET /agents/:name/status` | Memory stats, compactor failures, inbox, binding (no secrets), active version, alarm |
| `GET /agents/:name/view` | The rendered view |
| `GET /agents/:name/zoom?id=&n=` | The same as the `zoom` tool |
| `GET /agents/:name/log?from=&limit=` | Raw log |
| `PUT /agents/:name/run-binding` | Bind or renew the Company OS run grant |
| `PUT /agents/:name/world-steward` `{enabled}` | Turn the world steward on or off (see [Living world](#living-world)) |
| `GET /agents/:name/self-updates` | Versions without code, plus events |
| `GET /agents/:name/self-updates/:n` | One version, including its source, for review |
| `POST /agents/:name/self-updates/:n/activate` | Activate after a human approval |
| `POST /agents/:name/self-updates/rollback` `{to_version, reason}` | Restore a previously approved version |

Agent names match `^[a-z0-9][a-z0-9._-]{0,62}$`.

## Tests

```sh
npm ci
npm test            # vitest run in local workerd (@cloudflare/vitest-plugin)
npm run typecheck
```

The suite has 80 tests:

- `memory.test.ts`: log, tree and view invariants, zoom reachability, byte-limit feedback, retry.
- `do-sqlite.test.ts`: Pi Durable storage conformance on DO SQLite.
- `agent.test.ts`: fresh-context turns, alarm compaction, waiting for memory, eviction, steering.
- `governance.test.ts`: authorize, settle, approval, deny, grant secrecy, HTTP auth.
- `self-update.test.ts`: approve, reject, unapproved allow, sandbox, rollback, auto-rollback, immutability.
- `world.test.ts`: world tools (routes, authorize/settle, risks, 422), `world` memory messages and the kind migration, the world steward (once per failure, per-sweep cap, disabled/unbound, alarm) and its operator route.
- `models.test.ts`: the provider seam, including that the Anthropic key comes only from the secret.

**macOS with `node_modules` on an external volume:** macOS re-scans native
binaries launched from that volume on every launch, about 65 s for `workerd`,
which exceeds Vitest's 90 s runner start limit. Copy the binaries to the boot
disk and point the tools at the copies:

```sh
export MINIFLARE_WORKERD_PATH=/path/on/boot/disk/workerd
export ESBUILD_BINARY_PATH=/path/on/boot/disk/esbuild   # same version as @cloudflare/vitest-plugin's esbuild
export NAPI_RS_NATIVE_LIBRARY_PATH=/path/on/boot/disk/rolldown-binding.darwin-arm64.node
```

## Deploy runbook (not executed)

Requirements:

- Workers Paid plan, needed for Worker Loader. Dynamic Workers have been in
  open beta since 2026-03-24 and are
  [Paid-plan only](https://developers.cloudflare.com/dynamic-workers/).
- Durable Objects with SQLite storage.

Without a `LOADER` binding, the agent still works. Proposals that contain extension code are refused (503), and an active extension is marked faulted and rolled back.

```sh
cd services/companyos-pi-durable
npm ci && npm test
npx wrangler login
npx wrangler secret put OPERATOR_TOKEN          # >= 32 random characters
npx wrangler secret put ANTHROPIC_API_KEY
npx wrangler secret put COMPANY_OS_BEARER_TOKEN # optional transport token for the Company OS host
npx wrangler secret put COMPANY_OS_PRINCIPAL_TOKEN # the agent's company principal token; Company OS admits route calls by it (the run grant headers are an extra check), and principal-scoped routes such as the living world refuse calls without it
# set COMPANY_OS_API_BASE in wrangler.toml [vars] (https origin of the Company OS host)
npx wrangler deploy --dry-run --outdir /tmp/pi-bundle   # verified locally: ~1.7 MiB, 319 KiB gzip
npx wrangler deploy
```

Then bind a run grant issued by Company OS for this agent:

```sh
curl -X PUT .../agents/<name>/run-binding -H "authorization: Bearer $OPERATOR_TOKEN" -d @grant.json
```

**Redeploys:** Durable Object storage belongs to the object, not to the code
version. A new deploy resumes the same logs, trees, transcripts and pending
tasks. The SQLite schemas only add tables; the log is never rewritten.
Rolling back a deploy means redeploying the previous commit against the same
storage.

The Company OS grant must allow:

- **MCP tools:** `company_os_discover_tools`, `company_os_describe_tool` and
  `company_os_call_tool`.
- **Native tools:** `pi_durable_self_update`, with workspace root
  `/pi-durable/<agent>`.

## Not implemented

These are not advertised above:

- WebSocket and hibernation streaming of turns. HTTP only.
- OptChat prompt-cache breakpoints (§8).
- Subagents (§9).
- Importing older histories.
- Deployment to Cloudflare. Not done; no account access in this lane.

## Sources

- Durable Objects:
  - [SQLite storage API](https://developers.cloudflare.com/durable-objects/api/sqlite-storage-api/)
  - [Alarms](https://developers.cloudflare.com/durable-objects/api/alarms/)
  - [State, `blockConcurrencyWhile`](https://developers.cloudflare.com/durable-objects/api/state/)
  - [Limits](https://developers.cloudflare.com/durable-objects/platform/limits/)
- Dynamic Workers:
  - [Overview and pricing](https://developers.cloudflare.com/dynamic-workers/)
  - [API reference](https://developers.cloudflare.com/dynamic-workers/api-reference/)
  - [Egress control](https://developers.cloudflare.com/dynamic-workers/usage/egress-control/)
  - [Bindings](https://developers.cloudflare.com/dynamic-workers/usage/bindings/)
  - [Open beta changelog](https://developers.cloudflare.com/changelog/post/2026-03-24-dynamic-workers-open-beta/)
- [Vitest integration](https://developers.cloudflare.com/workers/testing/vitest-integration/)
- [OptChat spec (gist)](https://gist.github.com/VictorTaelin/91837951a5ce5b38f341ec1ba1df6449)
- [Pi Durable](https://github.com/earendil-works/pi/tree/main/packages/durable)
- [rea](https://github.com/morluto/rea)

### Company bot lane (Zeron and teams)

Configure each Company OS agent's human-issued principal token in the Worker
secret `COMPANY_OS_AGENT_TOKENS`: a JSON object whose keys are
`<company UUID>:<company agent UUID>` and values are principal tokens. Set it
with `wrangler secret put COMPANY_OS_AGENT_TOKENS`; never put tokens in adapter
prompts, repository files, browser storage or logs. The backend vault stores
the operator bearer used to call this Worker. The shared legacy principal token
is not a fallback for this lane.

The Company OS external adapter posts authenticated `POST /wake` with schema
`hsm.company_os.external_adapter.wake.v1`, company_id, company_agent_id, run_id,
task_id, prompt and `instructions_bundle.run_binding` containing the server's
company_id, run_id, payload and signature. The Worker checks the principal
online and asks Company OS to validate the live signed run's exact identities
before admitting any model work. Revoked credentials and mismatched tasks,
agents or grants refuse admission. These checks also apply to retries, status
reads and alarm recovery. Result polling uses the server's result-only identity check: it retains token and signed run identity validation while allowing a previously produced result after execution is cancelled or suspended. It does not open or resume a model scheduler. New wakes and alarm recovery always use execution admission and match the Worker's current model.

Each bot maps to `PI_AGENT.idFromName("bot:<company UUID>:<agent UUID>")`.
Display names, team memberships and run IDs do not change that address. Its
SQLite retains Pi Durable checkpoints, OptChat messages/summaries/view and
idempotent run results across eviction. Bindings and inbox admission are atomic
and serialized; a second run cannot replace an active run's grant. Retry the
same run with the same task and prompt to retrieve its result without another
model turn. A verified same-run renewal updates its private stored grant and,
when that run still owns execution, the active tool grant. Completed older runs
remain pollable while a newer run executes, provided Company OS still admits
that older run's signed identity. Polling or retrying the older run never replaces
the newer run's active grant. Each authorized action captures its original grant
privately, so renewal cannot mix grant identities between authorization, the
effect and receipt settlement. These private snapshots are excluded from action
history and never enter OptChat or model input.

Wake returns `{status, requestId}` with the run UUID as requestId, optionally
`answer` when answered. It waits at most one second for a turn; subsequent
progress is durable. The backend polls authenticated
`GET /bots/<company UUID>/<agent UUID>/run-status/<run UUID>` and projects the
answered or unanswered result into the Company OS external-adapter ledger.
An active competing run returns HTTP 409 and must be retried after completion.
The backend must retain the operator credential and perform reconciliation;
the Worker does not send unauthenticated callbacks.

The historical `/agents/<name>` operator surface is disabled by default.
`ALLOW_LEGACY_OPERATOR_AGENTS="true"` explicitly enables it, with its existing
operator-owned identity and shared principal configuration. Its namespace is
separate from UUID-addressed bots. Native Zeron routes must use the Company OS
backend, never expose the operator or principal credentials to the desktop.

Durable memory is not the provider's transient prompt cache. Restarts recover
the bot's stored view; prefix reuse still depends on stable model, tools,
instructions, prompt prefix and provider retention. This lane does not claim
the gist's full cache batching/marking algorithm or measured live cache hits.

### Human approval pauses and continuation

A bot run with a pending exact approval returns `waiting_for_approval`, its
original run UUID as `requestId`, and at most 16 UUIDs in
`approval_request_ids`. An assistant's “waiting for approval” reply does not
complete the Company OS task. Pi retains the exact original tool request in
bounded private SQLite context; these arguments and signed credentials never
appear in the status response. Existing grants stay in their separate private
binding/action stores.

The backend verifies those approvals against the actual company, agent, run
and task, and applies a bounded pause deadline. It does not poll models or renew
execution grants while a human decision is pending. After verified approval it
reissues authority and sends the same wake/run/task/prompt with
`approval_continuation: true`. That marker is honored only for an existing
waiting run. Pi revalidates live execution authority, joins the original waiting
generation, and retries the privately stored exact calls through the normal
Company OS broker. The marker itself grants no permission. Reads can continue;
further writes in the waiting generation are held. Rejection or expiration
settles as a refusal rather than a successful task.

Successful effect results and receipts feed a deterministic continuation in
the same Pi conversation and task run. The original call is not repeated by
that model turn. Retries of completed continuations return their durable result.
If the Worker loses an effect response or crashes during an approved call, its
persisted execution marker prevents an automatic retry. The result says the
effect outcome is unknown and requires review of Company OS receipts; it never
claims that nothing happened. Durable successful results can recover the
continuation after eviction without executing the effect again.
