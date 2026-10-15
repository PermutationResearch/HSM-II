# Living world: the product builds the product from the product

Status (2026-10-15): on `main` behind the `living-world` Cargo feature, which
`full` includes. Kernel, host routes, ledger, standing grants, agent and MCP
tools, the Console page and the repair flywheel are built; see
[Verification](#verification). No live end-to-end repair cycle has been
recorded (`artifacts/world-repair/VERIFICATION.md`).

## Principle

A software factory is not automating the company as it is today. It is a
substrate in which the company develops its product while the product runs,
inside the product. Anyone in the company, whatever their discipline, changes
the product from the product, without a separate vendor tool. The only tool is
the product.

In Company OS that substrate is the **living world**: a per-company store of
small, checked function definitions and the data they keep. People ask for a
capability in plain words; an agent writes it as definitions with worked
examples; a person decides; from then on it runs with no model in the loop.
Each new request builds on what already exists.

```text
you ── "add a function that does this" ──▶ model (outside the world)
                                            instructions + registered tools
                                            observed world + conversation
                                                   │ registered tool call
                                                   ▼
                                     controller: Company OS routes
                                     authenticate · admit · validate · route
                                                   │
                                                   ▼
                                     world kernel: check · call · inspect
                                     (sandboxed Lisp, fuel-bounded, no I/O)
                                                   │ values, checks, failures
                                                   ▼
                                     results guide the model's next step
accepted definitions + data stay in the world; ordinary calls need no inference
```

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

## Pieces

| Piece | Where | Role |
|---|---|---|
| Kernel | `crates/company-os-world` | Reader, evaluator, builtins, buffered state, `World::check` / `call` / `eval_expression` / `inspect`. Pure: no I/O, no clock, no network. |
| Language guide | `crates/company-os-world/src/language_guide.md` | What models read before proposing (`GET …/world/guide`, `company_world_inspect include_guide=true`). |
| Ledger | `migrations/20261008010000__living_world.sql` | `company_world_versions`, `company_world_heads`, `company_world_state`, append-only `company_world_events`; RLS, human-only decider triggers. |
| Host | `src/company_os/world_http.rs` (family `living-world`) | Routes, admission, locking, re-checks, receipts. |
| Agent tools | `src/tools/world_tools.rs` | `company_world_inspect`, `company_world_history`, `company_world_propose`, `company_world_repair`, `company_world_call`. |
| MCP tools | `services/company-os-mcp-server` | `company_os_world_inspect`, `…_history`, `…_propose`, `…_call`, `…_request`. |
| Console | `web/company-console/app/workspace/world/page.tsx` | Ask, decide, run, repair, roll back, retire; saved data; ledger. |

## The loop

1. **Ask.** A person writes a request on the World page (or an agent calls
   `POST …/world/requests`). Company OS creates a task whose `step_policy`
   guardrails admit exactly the five world tools, records a `requested` event
   and a receipt, and hands the task to the chosen agent's chat.
2. **Propose.** The agent reads the world and the guide, then proposes one
   definition at a time: `(defn name "doc" [params] body)` plus at least one
   example. The kernel checks it: it must parse, use only known names (its
   parameters, bindings, builtins, accepted definitions), pass its examples,
   and keep every dependent definition's examples passing. Failing proposals
   are recorded as `failed_checks` and returned to the agent with the issues.
3. **Decide.** An owner or admin accepts or rejects on the World page.
   Acceptance re-checks against the world as it is at that moment; if the
   world has changed underneath and the proposal no longer passes, it becomes
   `failed_checks` instead. Accepted versions become the name's head.
4. **Call.** Agents (`company_world_call`) and people (the Run panel) call
   accepted definitions with JSON arguments, or evaluate a read-only
   expression. No model runs. A call that writes state commits its writes in
   the same transaction as its ledger event and receipt; a failing call commits
   nothing and is recorded with its error, definition stack and arguments.
5. **Repair.** From a failure, a person clicks "Ask an agent to repair it"; the
   agent uses `company_world_repair` with the failed event, and must include
   the failing arguments as an example with the correct result, so every
   failure becomes a test.
6. **Roll back / retire.** An owner or admin moves a head back to any earlier
   accepted version (re-checked against the current world) or retires a
   definition nothing else uses.

## Governance

- **People decide.** Decision, rollback and retire routes are in the
  human-approval lane (`HUMAN_APPROVAL_ROUTES`), require an owner or admin
  human membership, and the tables carry `company_forbid_model_driven_decider`
  triggers, so no agent can accept a definition even with a forged route.
- **Effects are explicit.** Each definition's effect is computed transitively:
  `pure`, `reads_state` or `writes_state`. A person may accept their own pure
  or reading proposal; a state-writing proposal written by a person needs a
  second person (`separate_verifier`).
- **Narrow grants.** World tools are not in the deployment baseline. A world
  request's task admits exactly the world tools through its `step_policy`;
  everything else a run may do is unchanged. A company that wants world tools
  in every run grants them through a runtime-policy delta.
- **Everything is on the ledger.** `company_world_events` is append-only
  (erasure of the whole company still cascades). Every mutation also writes a
  governed receipt in its own transaction.
- **Immutable versions.** Source, examples and provenance never change after a
  proposal; a decided version never changes at all.

## Limits

| Limit | Value |
|---|---|
| Fuel per call / per example | 200,000 evaluation steps |
| Nesting | 400 evaluation levels; 128 reader levels |
| Collection / string size | 100,000 elements / 1 MB |
| Source per definition | 64 KiB; at most 32 examples |
| Active definitions per company | 500 |
| World state | 10,000 keys, 256 KiB per value, 8 MiB total |
| Call arguments / examples payload | 256 KiB |

A call loads the company's whole world state into memory; the 8 MiB cap keeps
that bounded. State-writing calls are serialised per company with an advisory
lock; pure and reading calls are not.

## What it does not do

- It does not change Company OS's own source code. Changing the platform's
  Rust/TypeScript from inside the product (agent edits in an isolated
  worktree, preview, review, merge, roll back) is a separate lane, not built
  here.
- Definitions cannot perform I/O: no HTTP, email, files or payments. Requests
  that need them should be answered plainly as out of scope; the agent prompt
  says so.
- World definitions do not yet back Console pages or surfaces directly; people
  run them from the World page and agents from tools.

## How it connects

[LIVING_WORLD_INTEGRATION.md](LIVING_WORLD_INTEGRATION.md) maps the world onto
the Zeron desktop app, Pi Durable's governed self-update, and the OptChat
memory implementations, with the work and decisions still open.

## Verification

Commands, from the repository root:

```bash
cargo test -p company-os-world                                   # kernel: 24 tests
node --test scripts/plugin-ring-contract.test.mjs                # family wiring
node scripts/company-os-mutation-auth-inventory.mjs --check      # admission lanes
node scripts/company-os-mutation-receipt-coverage.mjs --check    # receipts
npm --prefix web/company-console run test:world                  # Console data layer
```

Host tests: `tests/world_grants_http.rs` (`#![cfg(feature = "living-world")]`;
standing grants, Pi admission and runtime, repairs in `tests/world_grants_http/`).
The MCP client tests live in `services/company-os-mcp-server/src/client.test.ts`.
Route existence is in `tests/company_os_routes.rs`; admission classification in
`http_ops.rs` (`living_world_routes_use_tools_scope_and_the_human_lane_for_decisions`).
