# Company Surface Runtime: architecture and rollout plan

**Status:** implementation in progress, 2026-10-05. This document defines the
contract and tracks the evidence needed before each rollout gate is complete.

### Implementation status

The repository now has a shared v0 document validator, tenant-scoped durable
document and event tables, authenticated publish/read/list/replay endpoints,
read-only Zeron and Console projections, and a Console submit path into the
existing AgentChat queue. The Company OS event stream revalidates access and
supports `Last-Event-ID`; snapshots and persistent idempotency results support
replay after compaction. MCP adapters list and publish through the same API.
Trusted extensions can publish only with the explicit `ui:surface:publish`
grant and a signed manifest declaration. Zeron supports linked task/run open
requests and linked-task split requests; separate local host grants and an
operator click are required. An isolated local PostgreSQL proof applies the
migration chain and verifies tenant-filtered reads, cross-tenant write denial,
append-only events, latest-document compaction snapshots, actor attribution,
and retained idempotency results. Reproduce it with
`bash scripts/company-os-gateway-postgres-schema-e2e.sh`; the Surface proof is
in `tests/fixtures/company_os_surface_runtime_live_e2e.sql`. Application restart, authenticated
multi-principal stream convergence and revocation, and end-to-end AgentChat
resume through policy and receipt recording remain open.

Current gate boundaries:

| Gate | State | Remaining evidence or work |
|---|---|---|
| 0. Contract | Implemented in code | Run the same persisted fixture through Rust, Zeron, and Console runtime validators. |
| 1. Durable host | Implemented; isolated PostgreSQL proof passed | Verify application restart persistence, endpoint replay, and stale revision conflicts through the Company OS runtime. |
| 2. Read-only clients | Implemented in code | Exercise both clients against the persisted fixture and verify approval references cannot decide approvals. |
| 3. Interaction | Partial | Console submit queues and requests AgentChat obtain; verify one-delivery behavior and the resulting policy/approval/receipt path against a live database/runtime. `surface.change` is recorded as an event; it does not mutate the document. |
| 4. Collaboration | Implemented; isolated compaction proof passed | Authenticated replay, per-company compaction watermarks, latest-document snapshots, and persistent idempotency results are present. Verify two-principal stream convergence and revoked-stream termination through the Company OS runtime. |
| 5. Ecosystem | Implemented in code | MCP list/publish, signed-manifest extension publication, and capability-checked Zeron open/split requests are present. Verify extension quota/provenance and workspace grant denials against a live database and desktop session; a second harness adapter remains follow-on work. |

Keep `NEXT_PUBLIC_COMPANY_SURFACES=1` and `HSM_COMPANY_SURFACES=1` disabled
outside the internal cohort until the outstanding database and runtime
evidence is recorded. Desktop workspace composition is separately disabled by
default. Set `HSM_COMPANY_SURFACE_WORKSPACE_OPEN=1` to allow an operator to
open a linked task or run, and `HSM_COMPANY_SURFACE_WORKSPACE_SPLIT=1` to allow
an operator to split the workflow view with its linked task. Each activation
re-reads the stored document and records a `surface.action`; it cannot open an
unlinked resource or execute a command. The browser Console displays these
requests as informational content.

## Product boundary

Company OS Desktop is the native Zeron application in
`external/company-os-desktop/apps/zeron` ([ADR 0004](../adr/0004-zeron-desktop-is-canonical.md)).
The browser Console is an additional client. Both should render the same
semantic Surface document while the Company OS API owns identity, access,
durability, and event ordering. A terminal or ACP session can produce a Surface,
but neither PTY escape sequences nor MCP messages define the Surface protocol.

The platform already owns company, task, run, artifact, approval, and governance
records. A Surface is a versioned, interactive **projection** linked to those
records. It is not a second task ledger, approval authority, or arbitrary
executable UI. An Artifact is a durable output; a Surface is the current
interactive view of work and may refer to artifacts by stable identity.
The base Surface contract and storage belong to the Company OS core alongside
workspaces and runs. Transport adapters and richer domain components can remain
optional product families under the [plugin ring](./PLUGIN_RING.md).

```text
agent / run / extension -- publish --> Company OS API -- subscribe/read --> native desktop
                                      |                         browser Console
                                      +-- governance + action APIs

external harness -- Company OS MCP --> context, tools, actions
external harness -- Surface adapter --> semantic UI documents and events
```

MCP is the harness capability path. The existing
`services/company-os-mcp-server` already exposes Company OS capabilities; it
can later offer Surface publication tools without making MCP the UI wire format.
The protocol is a JSON contract carried by authenticated HTTP initially. A
stream, IPC, SDK, or PTY adapter can carry the same contract later.
No Tern SDK or OMP source checkout is required for this architecture; the
existing [Tern/OMP draft](../plans/2026-10-04-omp-tern-surface-protocol.md)
addresses a separate harness integration path.

## Surface contract v0

The wire schema identifier is `hsm.company_os.surface.v0`. A publish request
supplies `schema`, `kind`, `title`, optional existing record links, and `tree`.
The read document wraps the validated draft in `content` and adds this
server-owned envelope:

| Field | Meaning |
|---|---|
| `id`, `revision` | Server assigned identity and monotonically increasing server revision. |
| `companyId`, `owner` | Tenant binding and authenticated publishing principal. Both are assigned or checked by the server, never trusted from model output. |
| `lifecycle` | `active`, `waiting`, `completed`, or `archived`. The server owns transitions and timestamps. |
| `provenance` | `agent`, `runtime`, or `extension`, plus the source identity. This is shown in client chrome. |
| `createdAt`, `updatedAt` | Server timestamps. |

The nested `content` object contains `schema`, `kind`, `title`, the optional
`runId` and `taskId` links, and the bounded declarative `tree`. A completed run
does not delete its Surface.

The first vocabulary is deliberately small: `stack`, `row`, `section`, `text`,
`markdown`, `badge`, `kv`, `table`, `code`, `diff`, `artifactRef`, `resourceRef`,
`actionRef`, and a bounded `input` node. Every node has a stable key within its document. Leaf content
is data: no HTML, scripts, CSS, executable commands, arbitrary URLs, or native
component names. Links resolve through known Company OS resource and artifact
identities, and the publisher validates each reference against the same company
before accepting the document. `artifactRef` identifies an existing artifact
UUID, `actionRef` identifies an existing approval request UUID, and
`resourceRef` uses `task:<uuid>`, `run:<uuid>`, `artifact:<uuid>`, or
`agent:<uuid>`. Unknown node types fail publication; a client that does not support
an optional type shows a bounded fallback instead of dropping the whole Surface.
Clients advertise supported schema and node types on read or subscription.
An `input` node supplies a trusted structural label and byte limit; submitted
text is untrusted user input and follows the existing AgentChat queue path.

Example agent owned content:

```json
{
  "schema": "hsm.company_os.surface.v0",
  "kind": "run_review",
  "title": "Launch review",
  "runId": "<existing run UUID>",
  "tree": {
    "type": "stack",
    "key": "root",
    "children": [
      { "type": "text", "key": "summary", "text": "Launch has two open blockers." },
      { "type": "table", "key": "blockers", "columns": ["Blocker", "Owner"], "rows": [["Auth migration", "Platform"], ["Rollback drill", "SRE"]] },
      { "type": "actionRef", "key": "review", "actionId": "<existing approval request UUID>", "label": "Review proposal" }
    ]
  }
}
```

The JSON above is the `content` field of a publish request. The complete
request is `{ "idempotencyKey": "...", "content": { ... } }`; updates also
require `expectedRevision`. The server supplies `id`, `revision`, tenant,
owner, lifecycle, and timestamps in its response. A model cannot set those
authoritative fields by including them in a request.

Publish is a full document replacement guarded by the expected revision for
v0. It makes retry and recovery explicit and avoids a patch language before
real clients need one. An identical idempotency key returns the prior result;
different content under that key is rejected. Server event history records
the publisher and document digest for each accepted revision. Renderers use
the last accepted snapshot, never partially received content.

### Trust and interaction

Agent published nodes are visibly labeled as agent content. Trusted Company OS
approval controls are rendered only from server readback of an existing,
company scoped approval or action record. An `actionRef` is navigation or a
request to inspect that record; its label is untrusted text. It cannot approve,
execute, or impersonate a host control. Installed extensions use the existing
versioned extension admission and permissions contract; installing an extension
does not elevate its published Surface document.

User interaction is a typed `surface.action`, `surface.change`, or
`surface.submit` event carrying `surfaceId`, expected `revision`, node key,
idempotency key, and user input. The authenticated server resolves the company
and principal, checks access, validates the node and input against the stored
document, appends the event, and returns the resulting revision or a conflict.
The event may enqueue an existing run or task input. It cannot itself invoke a
tool or settle approval. Consequential effects continue through the existing
Action Gateway, policy, human approval, and receipt paths. Replayed events must
return the prior result; stale revisions must be explicit conflicts.

Publication and events need bounded document size, depth, node count, text
length, table dimensions, and input size. Markdown and code are rendered as
untrusted content with the same safety rules as other Company OS documents.
Reads and subscriptions recheck tenant and principal access; a guessed Surface
ID never grants access. A stream reconnects from a server event cursor, then
fetches a snapshot if history was compacted. Surface state and events survive
the publishing process and desktop restart under the applicable retention
policy.

## First delivery slice: durable run review

Deliver **one** read and publish loop before general workspace composition.

1. Add a shared typed v0 document and validator in `crates/hsm-api-contract`.
   Pin the vocabulary and input bounds. Keep protocol data independent of GPUI,
   React, ACP, MCP, and PTY.
2. Add company scoped Surface storage, an immutable revision/event sequence,
   and authenticated publish/read/list endpoints in the Company OS API. Link a
   Surface to an existing run, verify the run belongs to the same company, and
   enforce owner/update policy. Use the canonical mutation authority and
   receipt patterns in `src/company_os/`.
3. Render the same fixture in Zeron and the browser Console. Start with a run
   review comprising text, table, artifact reference, and action reference.
   Display provenance in client chrome. Read only action references open the
   existing governed action or approval projection.
4. Publish a revision, end the run, restart the client, and reload the Surface.
   Verify same company persistence, cross company denial, stale revision
   conflict, unknown node rejection, and an action reference that cannot
   authorize an effect.

The first slice does not require a new model tool, extension SDK, PTY adapter,
or local MCP endpoint. Those become useful after the shared contract and
durability are proven. The current `ExtensionUiSurface` manifest declaration
is a useful discovery hook, but it is not a runtime document or a grant of UI
authority.

## Rollout gates

| Gate | Delivery | Evidence required to advance |
|---|---|---|
| 0. Contract | Shared v0 types, validator, fixture, and threat model. | The same valid fixture round trips in Rust and the desktop/web client types; unknown fields, executable nodes, oversized trees, and duplicate keys fail validation. |
| 1. Durable host | Company scoped publish, read, list, revision, and event storage. | A completed run retains its Surface across process restart; two companies cannot read or mutate each other's Surfaces; retries and stale revisions have deterministic results. |
| 2. Read only clients | Zeron and Console render the run review fixture with provenance and links to existing records. | Both clients show the same revision after restart; unsupported optional nodes show an explicit fallback; an `actionRef` cannot settle an approval. |
| 3. Interaction | Typed user events and resume through the existing run or AgentChat input seam. | A delayed user action resumes exactly once; existing policy, approval, effect verification, and receipt records explain the outcome. |
| 4. Collaboration | Subscription, replay cursor, and snapshot recovery. | Two principals with access converge on the same revision and see who acted; revoked access stops further reads and events. |
| 5. Ecosystem | Harness adapters and admitted extensions; controlled workspace composition. | A second harness publishes the same fixture without privileged client code; extension permissions and workspace operations remain separately enforced. |

Introduce gates 0–2 behind a capability flag in the internal build and keep
existing run, approval, and workspace views as the operator fallback. Enable a
small internal cohort only after gate 2. Expand to interactive and shared
Surfaces after gates 3–4 have denial, replay, and recovery evidence. Monitor
publication rejection rate, stale revision conflicts, render fallbacks,
read/subscription failures, and action reference open failures by schema and
client version. Roll back client exposure by disabling the capability; retain
stored documents and events for audit and migration. Do not make the new view
the sole route to an approval until its existing host owned control passes the
same governance checks in both clients.

## Follow on order

1. **Interaction and resume:** add typed input events, idempotent delivery to
   the existing run or AgentChat input seam, and an end to end approval resume
   scenario with the existing Action Gateway.
2. **Multi client updates:** expose ordered Surface changes through the run
   event stream or a dedicated subscription, with snapshot recovery. Verify
   two clients see the same revision and actor attribution.
3. **Harness adapters:** let Claude, Codex, Company Runtime, and other harnesses
   publish through a narrow SDK or authenticated adapter. Keep local MCP for
   company capabilities. No harness receives ambient Company OS credentials.
4. **Workspace composition:** implemented for linked task/run `open` and
   linked-task `split` requests. Expand the allowed resource types only with a
   specific local grant and authoritative resource validation. A published
   document never directly executes shell commands or changes the user's
   layout without an allowed operation and operator activation.
5. **Extension SDK:** map admitted, versioned extension contributions onto the
   same document vocabulary. Treat signed extension code and declarative agent
   content as distinct trust classes even when both use the same renderer.

## Decisions to resolve with a runnable prototype

- Whether Surface event storage shares `run_execution_events` or needs its own
  stream depends on retention, cursor, and permission requirements. In either
  case, Company OS remains the authority and run links are stable.
- Capability negotiation may stay at schema version plus a small optional node
  list until two real clients disagree on rendering needs.
- A TypeScript extension SDK is a likely fit for extension authors, but the
  SDK language should follow the admitted extension host contract rather than
  become the authority model for agent generated documents.

**Implementation is complete for v0 only when the cross client persistence and
denial checks in step 4 pass.** This document alone is a plan, not that proof.
