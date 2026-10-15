# RuntimePolicyDelta contract

RuntimePolicyDelta is the first safe bridge from eval/meta-harness output into
Company OS product governance.

Creating a delta is deliberately review-only. A reviewed delta becomes live
only through the explicit RuntimePolicy activation endpoint.

## Why this exists

HSM-II has several lanes that can discover better behavior:

- `hsm-eval`
- `hsm_meta_harness`
- Company OS agent-chat meta-harness scripts
- self-improvement proposals
- trace-to-skill and skill synthesis
- manual operator review

Before this contract, those lanes mostly wrote artifacts for inspection. The
RuntimePolicyDelta lane gives them one durable, audited inbox:

```text
eval or harness artifact
  -> RuntimePolicyDelta
  -> distinct authenticated verification and approved review
  -> digest-bound held-out evaluation
  -> bounded canary against the exact active baseline
  -> rollback plan bound to that baseline
  -> RuntimePolicy activation path
  -> worker context cites active policy version
  -> terminal task-run telemetry cites active policy version
```

## API

Create a review-only delta:

```http
POST /api/company/companies/{company_id}/runtime-policy/deltas
```

Body:

```json
{
  "source": "meta_harness",
  "source_ref": "runs/run_123/cand_004/best_config.json",
  "title": "Increase retrieval context for planning tasks",
  "rationale": "Eval traces show repeated missing-context failures on planning tasks.",
  "delta": {
    "target_surface": "worker_context",
    "changes": [
      {
        "op": "set",
        "path": "/memory/top_k",
        "value": 5
      }
    ]
  },
  "evidence": {
    "eval_run": "runs/run_123",
    "score_delta": 0.12
  },
  "proposed_by": "hsm_meta_harness"
}
```

List deltas:

```http
GET /api/company/companies/{company_id}/runtime-policy/deltas?status=pending_review
```

Review a delta:

```http
POST /api/company/companies/{company_id}/runtime-policy/deltas/{delta_id}/review
```

Body:

```json
{
  "decision": "approve",
  "reviewed_by": "operator",
  "notes": "Approved as a candidate policy change; not activated yet."
}
```

Valid decisions:

| Decision | Resulting status |
|----------|------------------|
| `approve` | `approved_review` |
| `reject` | `rejected` |
| `supersede` | `superseded` |

Verification is a distinct authenticated action and must precede approval:

```http
POST /api/company/companies/{company_id}/runtime-policy/deltas/{delta_id}/verify
```

Activate an approved delta:

```http
POST /api/company/companies/{company_id}/runtime-policy/deltas/{delta_id}/activate
```

Body:

```json
{
  "version": "planning-policy-v2",
  "evaluation_run_id": "00000000-0000-0000-0000-000000000101",
  "canary_run_id": "00000000-0000-0000-0000-000000000102",
  "rollback_plan": {
    "steps": ["Restore the activation-bound baseline version"]
  }
}
```

Both cited rows must be passed, current-dataset `company_eval_runs` records for
the canonical policy digest. The held-out run declares
`evaluation_kind=held_out`. The distinct canary run declares
`evaluation_kind=bounded_canary`, binds the exact baseline and rollback digest,
records rollback readiness, and has a blast radius no greater than 10%. Request
JSON cannot assert these results in place of the persisted runs.

Create/import responses and delta-list rows expose `candidate_digest`. The
active-policy response exposes `active_runtime_policy_digest`, including the
canonical no-active-policy digest before the first activation, so evaluators
can bind evidence without reimplementing canonical JSON hashing.

Read the active policy:

```http
GET /api/company/companies/{company_id}/runtime-policy/active
```

Rollback the active policy:

```http
POST /api/company/companies/{company_id}/runtime-policy/versions/{version_id}/rollback
```

## Storage

Table: `runtime_policy_deltas`

Important fields:

| Field | Meaning |
|-------|---------|
| `source` | Origin lane, e.g. `meta_harness`, `hsm_eval`, `manual`, `self_improvement`, `trace2skill`. |
| `source_ref` | Optional artifact path, run id, URL, or external identifier. |
| `delta` | Structured proposed change. This is not interpreted by live runtime yet. |
| `evidence` | Proposal context only; it is never sufficient activation evidence. |
| `status` | `pending_review`, `approved_review`, `rejected`, or `superseded`. |
| `review_*` | Reviewer decision metadata. |

Every create/review writes a `governance_events` row.

Table: `runtime_policy_versions`

Important fields:

| Field | Meaning |
|-------|---------|
| `source_delta_id` | Approved delta that produced this live version. |
| `version` | Operator-provided version string or generated `runtime-policy-{delta_id}`. |
| `policy` | JSON copied from the approved and gated delta. |
| `evidence` | Server-owned activation verdict, immutable identity/review receipts, eval and canary run ids, and the exact rollback baseline and plan. |
| `is_active` | Exactly one active version per company. |
| `rolled_back_at` | Rollback timestamp when deactivated by operator. |

Activation and rollback write system-origin `governance_events` rows. Rollback
restores the exact prior version recorded at activation. A first activation is
bound to the explicit no-active-policy bootstrap baseline and rollback returns
the company to that state.

## Runtime effects

- Worker context includes the active policy id, version, title, and source delta.
- Terminal task-run telemetry events include `active_runtime_policy`.
- Proposal, verification, approval, evaluation, and canary records are inert on
  their own. Only the fail-closed activation transaction changes runtime
  authority.
- No environment variable can skip runtime-policy verification or activation
  evidence gates.

## Observed rollout and manual restoration

Activation freezes all enabled company kill criteria (one to 100), their explicit
scorer revisions, metric/comparator/threshold/window, and the current dataset
content hash in immutable version evidence. Policy and evidence content cannot
be edited after version creation. Each version UUID identifies one activation
generation. Current criterion edits apply only to future activations.

`POST /api/company/companies/{company_id}/runtime-policy/versions/{version_id}/monitor`
accepts `expected_candidate_digest` and `expected_baseline_digest`. It chooses
latest persisted postactivation evaluation windows itself. Rows must explicitly
bind `runtime_policy` / `rollout`, this generation UUID, candidate, baseline,
and the frozen scorer. Missing outcomes, NULL metrics, incomplete windows or a
changed dataset produce `unknown`. Complete consecutive breaches produce
`firing`. Append-only observations retain actual run IDs, metric values and
criterion revisions. Neither state changes live policy automatically.

Restoration requires an authenticated human with the existing owner/admin
permission-change authority, a nonempty `reason`, and exact
`expected_candidate_digest` / `expected_baseline_digest`. The active response
provides these fields and the version ID in `rollback_binding`; the console
uses that binding automatically. Old unbound requests fail closed. Before
restoring, the handler locks and recomputes the original baseline's content
digest. Agent-owner authority, stale bindings and unavailable/altered baselines
are refused with attributable governance receipts. Version content and rollout
history remain intact.

These lifecycle regressions exercise synthetic governed fixtures; they are not
customer workload quality benchmarks or live provider conformance evidence.
