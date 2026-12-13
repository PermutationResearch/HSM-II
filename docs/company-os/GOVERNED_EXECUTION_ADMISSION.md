# Governed execution admission

Every fresh canonical native-worker run records one
`hsm.company_os.governed_execution_admission.v1` receipt in
`company_governed_execution_admissions`. The receipt is inserted in the same
tenant transaction that creates the run, seals its effective guardrails, binds
branch or subagent lineage, snapshots task-run state, and appends the
`execution_start` event.

This is the join point for the Company OS operating contract. It does not
replace the domain ledgers or grant authority. Each domain keeps its own deep
module and the admission receipt records how their decisions composed for one
run.

## Admission invariants

A fresh run does not commit unless all of these statements hold:

1. **Tenant:** company, task, and run identities form one tenant-scoped foreign-key tuple.
2. **Work state:** immutable task events replay without gaps and match the locked task projection.
3. **Accountability:** production admissions carry an active company-agent identity resolved by the hard-budget gate.
4. **Human gate:** `requires_human` is false under the task admission lock.
5. **Budget:** the accountable identity and monthly ceiling snapshot are recorded; an applicable run-tree ceiling is resolved after branch/subagent lineage is bound. Provider attempts continue to recheck the tree ceiling before crossing the network seam.
6. **Provenance:** the normalized execution intent is retained when present; server-origin execution is explicitly identified otherwise. Both bind the immutable execution-envelope digest.
7. **Memory:** the envelope and receipt retain the exact admitted memory IDs and a digest of the rendered memory section. Policy-disabled, state-first, policy-resolution failure, no-memory, byte-budget, and legacy-envelope omissions are explicit; an omission never becomes an empty success claim.
8. **Enterprise context:** requested task capability references are retained with the available snapshot/policy-head counts. If the task did not request enterprise context, the receipt says so explicitly. Actual data reads still revalidate purpose-scoped access policy at their owning seam.
9. **Economics:** company, task, and run identities are bound to the workflow-economics evidence stream. Value remains unknown until qualifying terminal, spend, and human-effort evidence exists.

The database enforces the receipt shape, tenant identity equality, required
domain dispositions, and append-only history. PostgreSQL row-level security
applies the same `company_id` authority as the source ledgers.

## Reconstruction

The run-story projection returns the receipt at
`receipts.governed_execution_admission`. Operators can therefore inspect the
admission contract beside approvals, usage, spend, artifacts, forks, terminal
receipts, and economics evidence from one MVCC snapshot.

Legacy runs created before this migration return `null`; absence is not
retroactively presented as proof. Reconciliation or backfill, if introduced,
must retain that distinction instead of inventing historical admission facts.

## Scope

This slice covers the canonical native-worker path, including its branch and
subagent origins. Catalog-backed external effects keep their existing
prepare/commit/reconcile receipts and are not falsely represented as native
worker admissions. Extending the same cross-domain receipt interface to those
adapters requires adapter-owned evidence for cost reservation, external
finality, and enterprise-data purpose.

## Confirming a deferred OpenAPI order

For a credential-free HTTPS connector, include a `reconciliation` map in
`POST /api/company/companies/{company_id}/openapi/ingest`. Each key names
one mutation's OpenAPI `operationId`. Use this only if the provider can look
up the exact order by an immutable, non-secret identifier supplied with the
original request. In this example the provider uses the task UUID as that key.

```json
{
  "reconciliation": {
    "dispatch": {
      "mode": "operation_lookup_v1",
      "method": "GET",
      "path": "/work-orders/{operation_id}",
      "operation_id_arg": "task",
      "state_pointer": "/state",
      "accepted_values": ["completed"],
      "failed_values": ["failed"]
    }
  }
}
```

When a dispatch reports `reconcile_required`, keep its execution ID. Send
`POST /api/company/companies/{company_id}/tools/executions/{execution_id}/reconcile`
with the tools permission and an empty JSON object. Company OS reads the
provider on the connector's original origin. HTTP 202, missing records,
pending states and unavailable providers leave the order unresolved.
Check the settlement state and receipt ID before recording an outcome.
Never resubmit the mutation to check its status. A catalog change or an
already settled execution returns a conflict.
