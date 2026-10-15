# Embedded application kernel

Company OS should let an operator start a new application or extend an existing
one by describing an outcome. The kernel supplies machinery to inspect, change,
execute, persist, and recover; application-specific behavior lives in versioned
capabilities, extensions, workflows, and surfaces. Accepted behavior must survive
the conversation that created it and remain available to later requests.

This adopts the embedded software factory direction described in
[Huntley's RAD article](https://ghuntley.com/rad/) and the managed-world loop in
the operator-supplied [oh-my-lisp reference](https://github.com/sm-th/oh-my-lisp).
It is an architectural requirement, not a claim of Lisp compatibility. Company
OS uses its Rust host and company-scoped Postgres authorities. The checked Lisp
that does exist is the [living world](LIVING_WORLD.md), a separate kernel with
its own human decisions (see the table below). A persistent Lisp worker inside
this JSON kernel would need a supported extension transport and the same
admission rules.

## Living world or application kernel?

Company OS has two application kernels. They share no storage, grants or
approvals, so build one application in one of them, not split across both.

| | Living world | JSON application kernel |
|---|---|---|
| Doc | [LIVING_WORLD.md](LIVING_WORLD.md) | [EMBEDDED_APPLICATION_KERNEL.md](EMBEDDED_APPLICATION_KERNEL.md) |
| What you build | Named functions in a small checked Lisp, with worked examples, over per-company key/value state | A JSON program: typed models, records, bounded expression functions with outcome checks, form/table/dashboard screens |
| Who makes it live | A person: an owner or admin accepts each definition. A state-writing proposal written by a person needs a second person. An agent can only propose. | The agent installs a validated program under the host's capability token; a candidate whose checks fail is refused |
| Later calls | Standing grants per agent, bound to definition versions, state-key scope, expiry and budgets; otherwise one exact approval | The extension capability token (`state:read` / `state:write`) and the MCP mutation phases |
| Failures | Every failed call is on the ledger and can open a repair episode (Beads, human-accepted candidate, verification) | The install is refused; recover with a checkpoint, restore or rollback |
| People use it at | `/workspace/world` | `/workspace/applications` |
| Agent tools | `company_os_world_*` (MCP), `company_world_*` (runs) | `company_os_application`, `company_os_application_inspect` |

Choose the **living world** for a business rule or calculation that people
must review before it runs, that agents and people will call again, and whose
failures should be tracked and repaired. Choose the **application kernel**
for a record-keeping application with its own screens that an agent iterates
on quickly. Neither kernel has network, file or other external I/O: sending,
paying or writing elsewhere goes through governed connectors.

## Execution loop

1. Resolve the company and application scope. A new application starts with no
   application-specific capabilities; existing company identity, policy, and
   records remain intact. Inspect existing source, schemas, capabilities, and
   state before extending an application.
2. A model outside the managed runtime proposes a bounded implementation through
   advertised tools. Bind the requested outcome to the task and candidate source,
   manifest, package digest, and version. Do not treat prose as executable code.
3. The controller validates arguments, tenant identity, permissions, schemas,
   quotas, and applicable policy. Stage and verify a candidate before admission
   and activation; changing behavior must not bypass the extension lifecycle.
4. The host executes the admitted capability against authorized application
   state. Return actual values, errors, verification evidence, or an explicit
   approval/pause state to guide the next model step.
5. Retain accepted source and retrievable artifacts, exact version references,
   state, and execution evidence. A later request inspects and extends these
   objects. Installed deterministic behavior runs without new model inference;
   a capability that explicitly uses a model still needs its declared inference.
6. Recover through recorded workflow checkpoints or eligible predecessor
   rollback. Preserve failure evidence. Code rollback does not reverse external
   effects, restore deleted data, or supply an undeclared data migration.

## Existing seams and remaining proof

The first executable lane is `company_os_application`, with read-only discovery
through `company_os_application_inspect`. These use `POST` and `GET` respectively
on `/api/company/companies/{company_id}/extensions/applications` and the same
token-aware host used by lifecycle transports. It interprets bounded JSON
expressions, not Lisp or arbitrary source code. Programs and state share one
existing extension-state CAS row; updates retain earlier definitions (up to 32
revisions), and rollback restores the recorded predecessor without reverting
data. Candidate outcome checks must execute successfully for every function
before publication. Evaluation errors leave the prior world intact.

Standalone MCP, browser, and polling hosts must configure `HSM_COMPANY_OS_APPLICATION_TOKEN_FILE` with an existing
server-minted, unexpired, run-bound capability token for a trusted extension.
It needs `state:read` and, for installation, stateful calls, and rollback,
`state:write` on exact resource type `extension_state`, resource ID
`<namespace>/<application_id>`. The token remains outside model arguments and
results; MCP mutation approval policy and host token validation still apply.
Inspection needs read authority without mutation approval. No
extension is silently trusted or granted authority by this tool.

An agent can translate “add a persistent counter” into this installation action:

```json
{
  "action": "install",
  "initial_state": 0,
  "program": {
    "schema": "hsm.company_os.application.v1",
    "functions": {
      "increment": {
        "output": {"op":"add","left":{"op":"state","pointer":""},"right":{"op":"literal","value":1}},
        "next_state": {"op":"add","left":{"op":"state","pointer":""},"right":{"op":"literal","value":1}}
      }
    }
  },
  "checks": [{"function":"increment","input":null,"state":0,"expected_output":1,"expected_state":1}]
}
```

Use a new application ID with `expected_version: null` to create it. Inspect
returns `entry.valueVersion`; pass that version with
`{"action":"call","function":"increment","input":null}`. To extend it,
submit the complete revised program and checks, omit `initial_state`, and use
the current version. `{"action":"rollback"}` reactivates the predecessor.
All changes remain under the same company, extension, namespace, and application
ID. This lane installs bounded declarative screens as part of a program. It does not install arbitrary binaries or execute external integrations.
Namespace and application IDs are flat ASCII identifiers without slashes, so
the exact `<namespace>/<application_id>` authority address is unambiguous.

Supported expressions are records, record_upsert, record_delete, literal, input/state JSON pointer, checked addition,
string concatenation, object/array construction, equality, and lazy conditionals.
Each function defines `output` and optional `next_state`; both evaluate against
the same pre-call state. Limits are 64 functions, depth 32, 1024 expression nodes,
64 KiB input/state/output values, and the existing 256 KiB world-state limit.
The HTTP envelope is capped at 256 KiB. A stale CAS fails without retrying an
effect; inspect independently after an ambiguous transport failure.

| Responsibility | Repository seam |
| --- | --- |
| Inspect registered behavior | `extension_platform.rs` inspection, `extension_registry.rs`, tool catalog |
| Validate and dispatch | `extension_host.rs`, `extension_host_dispatch.rs`, extension policy and trust |
| Persist application state and artifacts | `extension_state.rs`, `extension_artifacts.rs`, company-scoped host namespaces |
| Activate and recover versions | `extension_rollout.rs`, admission, canary, promotion, eligible predecessor rollback |
| Render application projections | `surfaces.rs`; publishing a surface does not execute its actions |
| Guide connected agents | MCP initialization instructions in `services/company-os-mcp-server/src/operating-contract.ts` |

These seams supply foundations, not proof of a complete prompt-to-application
factory. An end-to-end acceptance run must start with an empty application scope,
request a capability, build and admit it, execute it, restart the worker, and
invoke the retained capability without inference. It must then extend an existing
capability while retaining its state and demonstrate recovery after a failed
candidate. Record exact tools, versions, receipts, readback, and restart evidence.
Until that run succeeds, report prompt-driven installation/recovery as unverified.
If a host lacks a required seam, identify it and keep the candidate inactive.

Run `bash scripts/company-os-application-kernel-smoke.sh` for disposable real
HTTP/PostgreSQL acceptance. It creates a fresh local database, exercises installed
code across a fresh host and pool, update, failed candidate, stale CAS, rollback,
read-only grants, and revoked authority, then removes only that test database.
These deterministic tests do not certify a model's natural-language translation.

`bash scripts/company-os-application-chat-smoke.sh` is the separate opt-in,
real-provider acceptance. It uses a disposable database and the configured
OpenRouter key/model and paid-work accounting prices, executes actual AgentChat
requests through admission, and never substitutes mocked model responses.
Set `HSM_APPLICATION_BROWSER_ACCEPTANCE=1` to save the customer through the real
Applications UI and verify retained customer/reminder screens after restart.
`HSM_APPLICATION_BROWSER_REPORT_DIR` chooses a persistent directory for
secret-free browser reports and screenshots. Fixture credentials stay in private
temporary files; the browser uses isolated device identity files, not the macOS
Keychain. Deterministic fixtures replace the HTTP host and database pool.
Browser-enabled chat acceptance additionally launches, stops, joins and restarts
a separate API operating-system process using the production router;
`HSM_APPLICATION_PROCESS_RESTART=1` also selects that mode without the browser.
On constrained machines, `HSM_APPLICATION_ROOT_CODEGEN_UNITS=16` changes only
the root package's test code generation; dependency settings and the repository
disk/memory guards remain intact. A resource-guard exit is a failed build, not
acceptance evidence.

See [the universal extension contract](./UNIVERSAL_EXTENSION_CONTRACT.md) for
authority and rollout rules and [the world model](./world-model-and-intelligence.md)
for canonical operational state. Embedded interfaces and model services use those
authorities rather than creating a second application ledger.


## Typed records and installed screens

Programs can declare `models` and `screens`. A model declares fields with `kind`
(`string`, `number`, `boolean`, or `reference`), optional `required`, and a
`references` model for relationships. Every record has a stable string `id`.
State stores records as `{"records":{"customers":[{"id":"c1","name":"Ada"}]}}`.
Missing collections represent empty new models. Unknown fields, duplicate IDs,
wrong types, and dangling references are refused before publication.

`{"op":"records","model":"customers"}` reads a collection.
`{"op":"record_upsert","model":"customers","record":{"op":"input","pointer":""}}`
returns the complete updated state; use it as a function's `next_state`.
Upsert replaces the record with the same ID; it does not merge omitted fields.
`record_delete` takes `model` and an `id` expression, and refuses deletion that
would leave a dangling relationship.

A screen descriptor is `{id,title,kind,model,fields,submit_function?,delete_function?}`.
Kinds are `form`, `table`, and `dashboard`; forms require a submit function.
Open `/workspace/applications` in Company Console to load the application.
The renderer supplies typed form values and stable IDs, displays retained rows,
and independently reloads after a save. The server broker requires a matching
company principal, injects host-only authority, permits function calls only to
installed screen bindings, and refuses stale versions. No inference is needed for a save.
The current renderer supports submission and record replacement, not a delete
button or a full visual screen editor.

Adding optional fields or empty models preserves data. Removing models/fields,
changing types/references, or adding required fields requires an explicit
`migration` expression in the install action. The controller evaluates it against
current state and validates the resulting state before the atomic CAS write.
A migration can deliberately change data; preview and checkpoint it first.

## Preview, history, and recovery

`preview` accepts the same program/checks/migration as installation, with
`initial_state` for a new application, and returns candidate state without
publication. Outcome checks still cover every function. Revisions and their
predecessors remain visible in inspection.

`{"action":"checkpoint","name":"before-reminders"}` stores the active code,
data, and workflows. At most four named checkpoints are retained.
`{"action":"restore","name":"before-reminders"}` deliberately restores all
three. Ordinary `rollback` retains data and workflows, and refuses if they are
incompatible with the predecessor program. `fork` with `target_application_id`
copies the world to an absent destination; the token must also authorize that
exact destination. All mutations require the source CAS version.

The Applications screen lists each revision's functions, models, screens and
predecessor, and exposes code rollback, named code/data checkpoints, branching,
and checkpoint restore. Restore requires both a chosen checkpoint and explicit
confirmation that code, data and workflows will be replaced; the server broker
also enforces that confirmation. Host authority must cover the branch destination.
Sample-data preview remains an application tool operation rather than a visual
preview editor.

## Deterministic workflows

`schedule` accepts `{id,function,input,next_due_ms,interval_ms?,enabled?}`.
Deadlines are Unix milliseconds; intervals are at least 1000 ms. `tick` uses the
controller's clock, runs due installed functions, and atomically publishes their
state together with advanced deadlines. Missed intervals coalesce; one-shot
schedules disable after success. A failed function or deadline overflow leaves
the entire tick unpublished. Up to 32 schedules are supported.

Start a host-authorized poller with:

```sh
node scripts/company-os-application-worker.mjs applications customer-tracker
```

The poller uses existing Company OS credentials and the configured application
token; it stops on refusal, expired authority, conflict, or execution failure.
It is opt-in and is not automatically started by Company OS boot.

`event` accepts `{event_id,function,input}` for authorized record/webhook delivery.
Its saved output is returned on replay, including a stale version. Reusing an ID
with changed function/input is refused. The 32-receipt limit refuses new events
rather than silently forgetting replay protection. This delivers authorized external events without automatically registering an
external webhook subscription.

`trigger` accepts `{id,model,function}` to subscribe an installed function to
record changes from ordinary calls. The input is `{model,before,after}`, with
null for a missing record. Creation, update, and deletion are detected by stable
ID, and unchanged records emit nothing. Trigger functions execute once after the
primary function, in the same CAS publication; failures reject the entire change.
Trigger-produced changes do not recursively trigger. At most 32 triggers and 128
changed-record events per call are accepted. `remove_trigger` with `id` removes a
subscription before changing its model/function. Tick and explicit event calls do
not currently fan out record triggers.

## Natural-language customer acceptance remains separate

Native AgentChat now advertises application inspect/change tools through
ToolRegistry, in addition to MCP. For native `/agent-chat`, configure
`HSM_COMPANY_OS_APPLICATION_BINDINGS_FILE` as a JSON array of
`{company_id,extension_row_id,namespaces:["applications"]}`. The extension must
already be trusted and granted state read/write; configuration never registers,
grants, or trusts it automatically. The company's admitted runtime policy must
also allow `company_os_application_inspect` and `company_os_application`; the
default read-only tool policy does not authorize installation or data mutation.
The admitted authenticated principal is
captured into the registry facade. Each approved tool execution rechecks that
principal and mints a two-minute token for the actual company/task/run and exact
application resources. Invalid configured bindings fail closed. The unconfigured
fallback requires a static token for the actual admitted run; a token for a
different run cannot authorize it. Verified native `/worker` turns also carry
the automatic binding snapshot; internal or legacy turns without an admitted
principal receive no automatic application authority.

The intended acceptance prompts are:

1. "Create a customer tracker in applications/customer-tracker with customer
   name and email, an intake form and a customer table. Verify and install it."
2. Submit a customer through its generated form and independently read it back.
3. Restart the application host and read the same customer again.
4. "Add follow-up reminders with a customer relationship and due date. Preserve
   the existing customers, functions, and screens. Verify and install the update."
5. Use the reminder form; reject an incompatible update; recover a checkpoint.

The HTTP/PG acceptance fixture covers stored descriptors, customer/reminder
execution, fresh host/pool readback, bad updates, CAS, event replay, schedule tick,
and recovery. It does not substitute for a real model conversation, browser
interaction, or operating-system process restart. Those require the separate
opt-in chat/browser acceptance above.

External email/calendar/document/task effects must use the existing capability
host, ToolRegistry, policy approvals, and effect receipts, and require an
actually registered connector or tool. Their availability is not implied by an
application definition. The new expression runtime does not yet dispatch those
effects automatically. That bridge needs durable effect intents committed with
application state, fresh run-bound authority, stable operation IDs across retries,
and reconciliation of uncertain external results; the current tool dispatcher
creates fresh invocation IDs per request. A
persistent Lisp worker remains a separate runtime extension, not an alias for
the JSON evaluator.

## Verification recorded on 2026-10-08

- Real HTTP/PostgreSQL kernel acceptance: 3/3 passed, including customer/reminder
  persistence, rejected updates, recovery, authority denial, events and triggers.
  This production build preceded the later narrow hosted-provider identity fix.
- Provider binding regression: failed on the prior source, then 15/15 passed in
  an isolated exact-source harness after the fix. Final production rebuild remains
  unverified.
- MCP build and 9 focused tests passed. Console typecheck and 4 application tests
  passed. Isolated device backend tests passed 2/2, with a red/green policy regression.
- Real model/browser/process-restart acceptance did not reach provider dispatch.
  The final resource retry stopped at the unchanged disk guard: `1561252 KiB free
  is below 1572864 KiB`, exit 75. No browser success or screenshot was produced.

Resume on a host with sufficient build capacity:

```bash
# 0.002 is the existing repository accounting estimate, not a provider-price claim.
HSM_APPLICATION_ROOT_CODEGEN_UNITS=16 \
HSM_LLM_PRICE_PER_1K_OUTPUT_TOKENS_USD=0.002 \
HSM_APPLICATION_BROWSER_ACCEPTANCE=1 \
HSM_APPLICATION_PROCESS_RESTART=1 \
bash scripts/company-os-application-chat-smoke.sh
```

Supply the desired `HSM_APPLICATION_BROWSER_REPORT_DIR` to retain successful,
secret-free reports/screenshots outside temporary test directories. Do not weaken
the resource guards or remove shared build artifacts to obtain a pass.
