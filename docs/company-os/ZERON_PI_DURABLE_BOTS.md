# Zeron bots and teams with Pi Durable

Zeron's bot entry point opens a Company OS room containing the selected stable
company-agent ID. A team room contains several such members. Human device
credentials create rooms and dispatch turns; each member's execution receives
its own task, run, signed grant and company-agent principal. The backend uses
the agent's configured adapter. Choose the external `pi_durable` runtime to run
that bot through Pi Durable; merely opening a room does not configure an agent.
Changing an existing bot's runtime binding requires a live human owner. A
membership-only owner can configure that binding and suspend or restore a bot;
ordinary members and model-backed owner labels cannot acquire that authority.

```mermaid
flowchart LR
  Z[Zeron bot or team room] --> C[Company OS task and run per bot]
  C --> P[Stable Pi Durable bot object]
  P --> O[OptChat history and saved view]
  P --> B[Company OS policy broker]
  B --> R[Read or simulate automatically]
  B --> G[Write within a bounded grant]
  B --> A[Wait for exact human approval]
```

## Execution and memory

The backend checks the task's stored assignment, issues the canonical run grant,
and calls the Worker's authenticated `/wake`. Operator transport credentials
remain in the backend vault. The Worker selects the human-issued agent token
from its protected `COMPANY_OS_AGENT_TOKENS` secret and verifies the company,
agent, task, run, provider and model online before inference or alarm recovery.
Cancellation and oversight suspension block new execution. Pending approvals
keep the same run nonterminal with at most 24 hours of cumulative human wait,
bounded by each request's original expiry. Pending wait creates no new inference
grant. Approval triggers fresh identity, assignment, cancellation and oversight
checks before exact-call retry and continuation under the same run. Unknown
effect outcomes stop for receipt review instead of automatic replay. Repeated
completed approved calls in the same run return their stored result and receipt
without another effect, including reordered JSON object keys and legacy stored
contexts. Result polling
validates the same signed identity but reads persisted results without opening
or resuming the model scheduler.

Each bot uses `bot:<company UUID>:<agent UUID>` as its Durable Object address.
Renaming a bot, reopening the app, and moving it between teams preserve that
address. Pi Durable checkpoints and OptChat's messages, immutable summary tree
and selected view remain in that object's SQLite. Bots retain separate memory;
room messages supply the shared task context. Existing name-addressed operator
histories remain in their original objects and are not automatically migrated
into the new bot objects. Same-run retries do not submit a
second model turn, and older results cannot replace a newer run's active grant.

The backend polls the exact run's result and settles it through the existing
Company OS task/run machinery. A missing Worker submission can be redelivered
under the same run ID with a renewed signed grant and cancellation fence.

## Native human controls

The bot roster admits live human owners and admins as well as existing
company-agent readers; its public projection omits private adapter configuration.
The Bots surface exposes World permissions. Humans can review checked
proposals, accept or reject definitions, issue and revoke bounded grants,
decide exact pending calls, inspect remaining call/write budgets, and undo
server-eligible writes. Grant confirmation carries the full accepted-definition
snapshot; the backend refuses a stale review. Grants bind the bot's stable ID,
function, key prefix, duration and budgets. A standing grant outlives natural
expiry of its issuance login token, while explicit revocation and loss of current
human membership, device or owner/admin authority still invalidate it. New human
actions require a live token. An out-of-scope write still requires
its exact human approval. Public expression requests remain read-only and refuse
attempted writes. Approval keys also fingerprint supplied expression source as
defense in depth; this does not expose a writing-expression path.
Native-action requests show their targets, command, egress, risk and run/task
context and use the existing native-action decision endpoint. Credentials do not
enter renderer RPC results.

## Cache preservation

Durable history and provider prompt caching are distinct. Pi Durable recovers
execution checkpoints; OptChat preserves the stored view and freezes each turn's
context. Provider cache reuse additionally requires matching model, account,
instructions, tools and prefix within retention. The implementation does not
claim the reference's full batching/cache-mark algorithm or measured live cache
hits. See [OptChat cache details](OPTCHAT_CACHE.md).

## Verification status

The Pi Durable full suite passed 101 tests across 10 files before the final
receipt-replay fixes. After those fixes, all seven approval-continuation tests
and typechecking passed; all seven regressions were proved red/green.
Native engine/UI compilation passed with the desktop's pinned Rust 1.97
toolchain. Two focused production transport tests passed using the unchanged
world module and exact extracted RPC arms, including a rerun of the preserved
binary. Full desktop crate tests stopped at the disk guard before execution;
that focused harness is narrower evidence.

All 24 public PostgreSQL HTTP integration tests passed with no failures or
skips in the supported core plus `living-world`, `external-adapters` and
`execution-lanes` composition. Reached guard-regression failures and the final
restored suite provide red/green evidence. Exact restored source hashes were
verified. Full-product code-generation attempts stopped at the disk guard
before tests; a separate default/full library type check reached root typechecking but was
stopped when storage crossed the required reserve; it remains incomplete. No
deployment, live desktop-to-Worker model call or live cache-hit measurement is
claimed.
