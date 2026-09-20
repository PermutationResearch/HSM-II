# CompanyOp IR and fused actions

`CompanyOp` is the minimal transport-neutral operation IR shared by
simulation, decisions, workflows, verification, and execution. Its seam lives
in `hsm-api-contract`; execution orchestration lives in `company-os-core`.

## Contract

A `CompanyOpPlan` is a digest-addressed, topologically ordered list of at most
64 operations. Each operation has a stable ID and kind, a capability and
effect class, object input plus its canonical digest, dependencies on earlier
operations, and—for `verify`—a typed verifier and expected observation.

The IR has no authority field. Unknown fields are rejected, so a model cannot
smuggle a permission, approval, credential, or self-authorization into a
proposal.

## Fused execution

`execute_fused_company_ops` accepts one plan, a verified principal, a separate
set of host-minted authority grants, time, and one execution adapter. This
saves the model/tool round trip for mutation followed by verification while
preserving distinct protocol stages:

```text
CompanyOpPlan proposal + host-minted per-effect grant
        ↓ preflight every grant before the first effect
execute mutation once → mutation receipt
        ↓ dependency edge
read-only verification → verification receipt
```

Every effectful operation needs a grant bound to the exact company, principal,
plan digest, operation ID, input digest, effect class, and validity interval.
Extra grants and grants for read-only operations are refused. All grants are
preflighted before the first effect. Each operation produces its own digest-
addressed receipt; verification failure never rewrites a successful mutation
receipt. An ambiguous external outcome becomes `reconciliation_required` and
stops the fused plan without retrying the effect. An adapter error or invalid
adapter result on an effectful operation is conservatively converted into the
same receipted reconciliation state; it is never returned as retry advice.

Adapters implement one small `execute` interface and return a classified
object result. HTTP, Postgres, connector, and workflow adapters remain
responsible for their existing admission, transaction, settlement, and receipt
ledgers.
