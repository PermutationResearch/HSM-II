# Receipt v1

A receipt records one action: who did it, on whose approval, and with what
evidence. Receipts are chained per system and customer, so anyone holding them
can check offline that no single receipt was edited and none was removed from
the middle. A receipt marked `external` must also show that a human approved
that exact request first.

Receipts are not signed. Whoever can rewrite the whole file can re-hash every
receipt after the change, and a log cut short at the end is still a valid
chain. A holder catches both only by keeping the chain head from an earlier
check ([Verify](#verify)).

That approval rule covers only what each producer marks `external`. The
verifier cannot see an outside action a producer left unmarked, or one that
wrote no receipt.

| Producer     | One receipt per                                                                     | Marked `external`                                                                   |
| ------------ | ----------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------- |
| Company OS   | sealed row of the governed ledger (`governance_events`) since 2026-10-01, by export | review deliveries, and committed extension effects whose class can leave the system |
| Hearth       | finished tool call                                                                  | calls of `class = 'outside'`                                                        |
| MailOps      | outcome of an approval-gated action                                                 | all of them                                                                         |
| Sentinel     | signed allow or block verdict                                                       | none: its verdicts judge other people's traffic                                     |
| Vercel Board | completed or failed task, or refused request, on a board running the watcher        | tasks labelled `external=true` when created                                         |

The research desk writes no receipt.v1 yet (see
[The five systems today](#the-five-systems-today)). Actions outside these
ledgers leave no receipt.

- Schema: [`schemas/receipt.v1.json`](../../schemas/receipt.v1.json)
- Verifier: [`scripts/receipt-verify.mjs`](../../scripts/receipt-verify.mjs), no dependencies
- Tests: [`scripts/receipt-verify.test.mjs`](../../scripts/receipt-verify.test.mjs)

## Example

```json
{
  "schema": "receipt.v1",
  "id": "mailops:approval-7f3a",
  "system": "mailops",
  "tenant": "gestion-velora",
  "seq": 42,
  "prev": "9f2c…",
  "at": "2026-12-01T14:03:00Z",
  "actor": "agent:operations-manager",
  "action": "email.send",
  "external": true,
  "request": "a81d…",
  "approval": { "by": "human:arnaud", "at": "2026-12-01T14:01:10Z", "request": "a81d…" },
  "outcome": "executed",
  "evidence": ["c4e0…"],
  "hash": "5b77…"
}
```

## Fields

| Field              | Meaning                                                                                                                        |
| ------------------ | ------------------------------------------------------------------------------------------------------------------------------ |
| `system`, `tenant` | Who wrote the receipt, for which customer. Together they name one chain.                                                       |
| `seq`, `prev`      | Position in the chain, and the previous receipt's `hash`. `prev` is `null` only when `seq` is 1.                               |
| `at`               | When the outcome happened, UTC.                                                                                                |
| `actor`            | Who acted: `agent:…`, `human:…` or `service:…`.                                                                                |
| `action`           | What was done, as a dotted name such as `email.send`.                                                                          |
| `external`         | True when the action reaches outside the system: an email, a payment, a third-party API, anything a customer or provider sees. |
| `request`          | Hash of the exact request arguments.                                                                                           |
| `approval`         | `null`, or the human who approved, when, and the request hash they saw.                                                        |
| `outcome`          | `executed`, `refused` or `failed`.                                                                                             |
| `evidence`         | Hashes of the evidence: inputs read, results returned, logs. At least one.                                                     |
| `hash`             | Hash of this receipt without the `hash` field.                                                                                 |

## One hash recipe

Every hash is SHA-256 in lowercase hex.

- **The receipt's own `hash`** is taken over its
  [RFC 8785](https://www.rfc-editor.org/rfc/rfc8785) form: keys sorted, no
  whitespace, UTF-8. The test pins this to the RFC's own sample, so a Rust,
  Python or SQL implementation can check it matches. Hearth's SQL is checked
  against the same reference.
- **`request` and `evidence` digests** use the producer's own recipe, named in
  its section below. The verifier only compares them: an approval must carry
  the same `request` digest as its receipt.

## The three rules

1. **Not edited.** `hash` matches the receipt.
2. **Nothing removed from the middle.** In each chain, `seq` goes up by one,
   `prev` equals the previous receipt's `hash`, and no `id` repeats.
3. **Approved first.** If `external` is true and the outcome is not `refused`,
   then `approval` exists, comes from a human other than the actor, covers the
   same `request`, and is dated no later than `at`. The approver and the actor
   are compared by name, ignoring the kind prefix and letter case, so
   `agent:bot` cannot be approved by `human:bot`. One approval covers one
   `executed` action: a retry after a `failed` outcome may carry it again, a
   second `executed` receipt may not.

A receipt with a missing field, a field of the wrong type, a field the schema
does not name, or a date that is not a real UTC instant (month 13, 30 February)
fails before any rule is applied.

Rule 3 is the invariant the product sells. A refused action needs no approval:
it never touched anything.

## Verify

```bash
node scripts/receipt-verify.mjs receipts.jsonl
```

The input is one receipt per line, in `seq` order within each chain. Chains from
different systems may interleave. Each chain must start at `seq` 1. Exit code 0
means every receipt passed, 1 means at least one failed (each failure is printed
with its line and reason), and 2 means the file could not be read.

Every run prints one `head` line per chain: the chain, its last `seq` and that
receipt's `hash`. Keep it, and pass it back the next time:

```bash
node scripts/receipt-verify.mjs receipts.jsonl --head company_os/<company-id>=<seq>:<hash>
```

The log must still contain that exact receipt. A log that only grew passes. A
log that was cut short, or rewritten at or before that receipt, fails with
`head_missing`. Without a kept head, the three rules show only that the file
agrees with itself.

Each system keeps its own chain, with no shared database and no coordination
between systems. Anyone holding the receipts can check them offline.

## Company OS export

```bash
node scripts/company-os-receipts.mjs --company <company-id> > receipts.jsonl
node scripts/receipt-verify.mjs receipts.jsonl
```

- One receipt per row of the governed ledger (`governance_events`), numbered
  in the company journal's order. Only sealed rows are included, so a later
  export starts with the same receipts and hashes.
- The chain starts when the company journal started (2026-10-01). Older rows
  are covered only by the journal's baseline entry and are not exported. Rows
  written since the runtime last sealed the journal appear after its next seal.
- The actor's kind comes from who acted, not from the row's `origin`, which is
  `system` on every governed receipt. Kinds:
  - `human`: a human membership, or an agent row with no model adapter.
  - `agent`: an agent row with an adapter.
  - `service`: anything else, such as workers and reconcilers.
- `external` is true for review deliveries, and for extension effects whose
  class can leave the system (external, financial, communication, identity or
  permission, destructive) once they are committed.
- Approvals come from `company_review_delivery_approvals` and from the passkey
  approvals of extension effects. Each is bound to the digest the human approved.
- Evidence is the hash of the ledger row plus the journal's `entry_hash`, which
  ties the receipt to Company OS's own chain.
- The exporter runs `psql` with the read-only login, preferring
  `HSM_COMPANY_OS_READ_ONLY_DATABASE_URL`. It sets the `hsm_company_readonly`
  role, because login roles hold no privileges until they set a group role.
  Everything runs in a read-only transaction under the company's tenant context.
- It refuses a company whose sealed rows are partly hidden, for example by a
  retention cutoff, because that chain would change between exports.

## The five systems today

Surveyed on 2026-12-01 from the code, not from live data.

| System        | Records today                                                                                               | Already has                                                                         | Missing for v1                                                                                                                                                                   |
| ------------- | ----------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Company OS    | `governance_events` and the company journal; `company_terminal_receipts`; approvals with decision envelopes | Per-company hash chain; approvals bound to a digest; human decider                  | Exported by `scripts/company-os-receipts.mjs` (see [Company OS export](#company-os-export)). Native hashes use Postgres `jsonb::text`, not RFC 8785.                             |
| Hearth        | `thread_tool_calls` and `thread_events`; `audit_events`                                                     | Hash chains per thread and globally; append-only triggers; approver in `decided_by` | Emits receipts itself (see [Hearth](#hearth)). Operator actions are not receipts yet.                                                                                            |
| MailOps       | `approval_requests`; `mcp_operation_executions` and `crm_tool_executions`                                   | Approval bound to `arguments_hash`; an agent role cannot decide                     | Emits receipts itself (see [MailOps](#mailops)). The decider's name is typed by hand.                                                                                            |
| Sentinel      | `rep_trust_receipts`: signed allow and block verdicts                                                       | Ed25519 signature; append-only in Postgres                                          | Emits receipts itself (see [Sentinel](#sentinel)). Its verdicts judge other people's traffic, so they map to `action: gateway.verdict` with `external: false`, not to approvals. |
| Research desk | `research-run-receipt/v1` in `research-runs.sqlite`                                                         | Content-addressed ids, immutable tables, recompute-and-compare                      | No actor, tenant, approval or chain. Only `compare_venue_prices` writes one.                                                                                                     |

## Hearth

Hearth writes a receipt itself, by trigger, in the transaction that finishes
each tool call (migration 97, Hearth's `docs/operations/receipts.md`). There
is no export order to settle: the receipt's place in the team's chain is fixed
when it is written.

- `external` is true for `class = 'outside'` calls. Those leave the machine,
  and Hearth always holds them for a person.
- `request` is SHA-256 of the call's arguments in Postgres jsonb text, the form
  Hearth's thread journal already hashes. The arguments cannot change once
  proposed, so the approved request is the request that ran.
- Read a team's log with
  `SELECT body FROM tool_receipts WHERE team_id = $1 ORDER BY seq`.

## MailOps

MailOps captures each outcome by trigger (schema migration 21), in the
transaction that records it, and seals the events into one chain per company
(`velora_mailops/receipts.py`, MailOps' `docs/receipts.md`).

- Every approval-gated action is `external`. A rejected or expired approval is
  `refused`; an executed MCP operation or settled CRM write is `executed` or
  `failed`.
- `request` is MailOps' `arguments_hash`: SHA-256 of
  `json.dumps(arguments, sort_keys=True, separators=(",", ":"), default=str)`.
  It escapes non-ASCII letters, but it is the digest the person approved, so
  the verifier's comparison still holds. The receipt's own `hash` is RFC 8785;
  a test pins it to this verifier's output on French text.
- Print a company's chain with
  `python3 -m velora_mailops --company <id> receipts`.

## Sentinel

Sentinel writes a receipt for each signed verdict into `rep_receipt_chain`, in
the transaction that stores the verdict, under a per-tenant advisory lock
(`src/receipt-v1.ts`).

- A verdict is `gateway.verdict` by `service:sentinel`, `external: false`,
  outcome `executed`, no approval.
- `request` is SHA-256 of the RFC 8785 form of
  `{tenant_id, request_id, trace_id, agent_ref}`. `evidence` is the verdict's
  `payload_sha256`.
- The existing Ed25519 envelope is unchanged; its own canonical form still
  sorts keys with `localeCompare`, so it is not the shared hash.
- Print a tenant's chain with `npm run receipts:export -- <tenant-id>`.

## Vercel Board

[Vercel Board](https://vercel.com/docs/board) coordinates people and agents
through channels, threads and tasks with leases. It has no approval records
and no receipts, so
[`services/board-receipts/receipts.mjs`](../../services/board-receipts/receipts.mjs)
adds them. It is a watcher, mounted on a Board kept on our own Postgres with
`postgres()`, and it writes one chain per board under the tenant it is given.

A task asks for approval with Board's own commands:

| Step              | Command                                                 | Receipt                                                                 |
| ----------------- | ------------------------------------------------------- | ----------------------------------------------------------------------- |
| The agent asks    | `tasks block <id> "<request>" --kind awaiting_approval` | none yet. The reason is the exact request the person is shown           |
| A person approves | `tasks unblock <id>`                                    | none yet. This is the approval                                          |
| The agent runs it | `tasks complete <id> "<request it ran>"`                | `executed`                                                              |
| The run fails     | `tasks fail <id> "<reason>"`                            | `failed`, for the request that was held. A reopened task must ask again |
| A person refuses  | `tasks cancel <id>` while it is held                    | `refused`, with the agent who asked as `actor`                          |

- `request` is SHA-256 of the hold's reason, and of the completion's result.
  When an agent runs something other than what was approved, the two differ
  and the verifier reports `approval_request_mismatch`.
- A new hold replaces the last one and its approval. A hold of another kind,
  such as Board's own `edited`, voids the request.
- `action` and `external` come from the task root's labels, `action=<name>`
  and `external=true`, read when the task is created. Changing them later
  changes nothing.
- `actor` and `approval.by` come from Board's actor kind: `person` is
  `human:`, `agent` (a profile) is `agent:`, and a deployment or workflow is
  `service:`, so a CI run that lifts a hold is not a person's approval.
- `evidence` is the hash of the Board event that ended the task and of the
  one that approved it.

What this needs from the deployment, and what it cannot prove:

- **Pin each agent's profile.** In Board, a profile is a name, not a
  permission: an agent holding its owner's credential can drop `--as` and lift
  its own hold. Give agents the board through a proxy that sets
  `x-board-profile` and `x-board-can`, as Board's `sandboxPolicy()` does.
- **The receipt follows Board's write; it is not in the same transaction.**
  A watcher retries a failed run, but off Vercel its retries live in the
  process, so a restart at the wrong moment can lose a receipt.
- **What ran is the agent's word.** Board coordinates and runs nothing, and
  its middleware does not see task changes, so nothing stops a run that
  differs from the approval: the verifier only reports it. Proof of what ran
  comes from the executor, such as Hearth or MailOps.

```bash
npm --prefix services/board-receipts test
npm --prefix services/board-receipts ci --ignore-scripts && bash services/board-receipts/test/e2e/run.sh
```

The second command plays three stories through Board's CLI against a real
Board on a throwaway Postgres: an approved run, a refusal, and a run that
differs from its approval. It needs PostgreSQL 16 binaries
(`HSM_TEST_PG_BIN`). Checked with `@vercel/board` 0.57.0, which is
experimental.

## Not in v1

Added only when a real need appears:

- **Signatures.** Needed once an outside party must verify without trusting our
  database. Sentinel's Ed25519 code is the starting point. Until then a kept
  head is the only check against a full rewrite.
- **Standing approvals.** One human approval covering a class of actions.
- **An "outcome unknown" state.** For example, MailOps `reconcile_required`.
- **Partial chains.** Verifying a slice that does not start at `seq` 1.
- **Evidence byte checks.** Fetching each evidence file and rehashing it.
