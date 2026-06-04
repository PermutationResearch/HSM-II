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
  -> human / verifier review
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

Activate an approved delta:

```http
POST /api/company/companies/{company_id}/runtime-policy/deltas/{delta_id}/activate
```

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
| `evidence` | Scores, traces, links, evaluator notes, or other proof. |
| `status` | `pending_review`, `approved_review`, `rejected`, or `superseded`. |
| `review_*` | Reviewer decision metadata. |

Every create/review writes a `governance_events` row.

Table: `runtime_policy_versions`

Important fields:

| Field | Meaning |
|-------|---------|
| `source_delta_id` | Approved delta that produced this live version. |
| `version` | Operator-provided version string or generated `runtime-policy-{delta_id}`. |
| `policy` | JSON copied from the approved delta. |
| `is_active` | Exactly one active version per company. |
| `rolled_back_at` | Rollback timestamp when deactivated by operator. |

Activation and rollback write `governance_events` rows.

## Runtime effects

- Worker context includes the active policy id, version, title, and source delta.
- Terminal task-run telemetry events include `active_runtime_policy`.
- Approval alone does not alter runtime behavior; activation is the boundary.
