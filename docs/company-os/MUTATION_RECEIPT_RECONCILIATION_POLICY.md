# Mutation receipt reconciliation policy

This policy covers the four ordinary HTTP handoffs whose durable database
mutation and side effect cannot share one transaction:

| Route family | Durable request action | Durable completion action |
| --- | --- | --- |
| dialogue ingest | `authored_dialogue_ingest_requested` | `authored_dialogue_ingest` |
| dialogue rewind | `authored_dialogue_rewind_requested` | `authored_dialogue_rewind` |
| dialogue fork | `authored_dialogue_fork_requested` | `authored_dialogue_fork` |
| workflow-frame successor preparation | `workflow_frame_successor_preparation_requested` | preparation/fork/task/intent receipts |

## Contract

1. The authenticated request receipt is committed after authority revalidation
   and before filesystem or successor orchestration begins. Its operation or
   preparation key is the retry identity, and a matching retry returns the
   existing request receipt rather than appending another one.
2. The side effect runs outside that short database transaction. A completion
   receipt is written only after the side effect reports success. A failure
   therefore leaves an intent without a success receipt; it never fabricates
   success to make the scanner green.
3. A response-loss or ambiguous side-effect result is
   `reconciliation_required`. Recovery may inspect the request and its
   completion evidence, but must not automatically replay an unknown external
   effect. A retry is permitted only when the existing operation's exact
   idempotency contract proves it is safe.
4. These routes make no cross-system atomicity claim. Filesystem state,
   successor state, and database receipts are reconciled by their existing
   idempotent helpers and immutable lineage, not by a second scheduler or an
   ungoverned compensating write.
5. Company deletion is separate: its correlated non-tenant deletion receipt is
   committed before the tenant cascade and is the durable audit record after
   the cascade. It is not treated as a filesystem-sidecar success receipt.

## Closeability evidence

The receipt coverage scanner and its contract test must continue to enumerate
all four request paths. Focused runtime tests must prove at least one success,
one idempotent retry, and one refusal or failure path for the dialogue and
successor families. SQL-role isolation and independent review remain separate
gates; this policy does not waive them.
