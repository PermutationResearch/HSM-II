# Receipt v1

Every action leaves a receipt. If the action touches the outside world, the
receipt proves a human approved that exact request first.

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

Every hash is SHA-256 in lowercase hex. JSON values are hashed in their
[RFC 8785](https://www.rfc-editor.org/rfc/rfc8785) form: keys sorted, no
whitespace, UTF-8. Raw files are hashed as bytes. The test pins the recipe to
the RFC's own sample, so a Rust or Python implementation can check it matches.

## The three rules

1. **Not edited.** `hash` matches the receipt.
2. **Nothing removed.** In each chain, `seq` goes up by one and `prev` equals
   the previous receipt's `hash`.
3. **Approved first.** If `external` is true and the outcome is not `refused`,
   then `approval` exists, comes from a human other than the actor, covers the
   same `request`, and is dated no later than `at`.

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

Each system keeps its own chain, with no shared database and no coordination
between systems. Anyone holding the receipts can check them offline.

## The five systems today

Surveyed on 2026-12-01 from the code, not from live data.

| System        | Records today                                                                                            | Already has                                                                         | Missing for v1                                                                                                                                                                   |
| ------------- | -------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Company OS    | `company_terminal_receipts`; approvals with decision envelopes                                           | Per-company hash chain; approval bound to `request_digest`; human decider           | Hashes use Postgres `jsonb::text`, not RFC 8785. `governance:` events carry no hash.                                                                                             |
| Hearth        | `thread_tool_calls` and `thread_events` (`tool.pending`, `tool.approved`, `tool.result`); `audit_events` | Hash chains per thread and globally; append-only triggers; approver in `decided_by` | Approval linked by `call_id`, not by request hash. No `external` flag. Hashes use Postgres text forms.                                                                           |
| MailOps       | `approval_requests`; `mcp_operation_executions` and `crm_tool_executions`                                | Approval bound to `arguments_hash`; an agent role cannot decide                     | Emits receipts itself (see [MailOps](#mailops)). The decider's name is typed by hand.                                                                                            |
| Sentinel      | `rep_trust_receipts`: signed allow and block verdicts                                                    | Ed25519 signature; append-only in Postgres                                          | Emits receipts itself (see [Sentinel](#sentinel)). Its verdicts judge other people's traffic, so they map to `action: gateway.verdict` with `external: false`, not to approvals. |
| Research desk | `research-run-receipt/v1` in `research-runs.sqlite`                                                      | Content-addressed ids, immutable tables, recompute-and-compare                      | No actor, tenant, approval or chain. Only `compare_venue_prices` writes one.                                                                                                     |

Company OS and Hearth already chain their records, so they are the cheapest to
move first: each needs one writer that emits `receipt.v1` beside its own row.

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

## Not in v1

Added only when a real need appears:

- **Signatures.** Needed once an outside party must verify without trusting our
  database. Sentinel's Ed25519 code is the starting point.
- **Standing approvals.** One human approval covering a class of actions.
- **An "outcome unknown" state.** For example, MailOps `reconcile_required`.
- **Partial chains.** Verifying a slice that does not start at `seq` 1.
- **Evidence byte checks.** Fetching each evidence file and rehashing it.
