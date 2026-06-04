# Native Snapshot + GEPA Harness

Company OS should not depend on OpenHands for the skill harness. The native path is:

```mermaid
flowchart LR
  Trigger["operator / workflow trigger"] --> Task["Company OS task"]
  Task --> Context["llm-context + bounded retrieval"]
  Context --> Snapshot["snapshot artifact / live tool adapter"]
  Snapshot --> Worker["HSM-II native ReAct worker"]
  Worker --> Tools["company_* tools + workspace/browser tools"]
  Worker --> Artifact["artifact-shaped final output"]
  Artifact --> Grade["cheap grader + verifier"]
  Grade --> Promote["GEPA / skill promotion gate"]
```

## Replacement Rule

Any architecture note that says "use OpenHands as the harness" maps to HSM-II native pieces:

| External idea | HSM-II native implementation |
| --- | --- |
| OpenHands SDK agent | `execute-worker` using the HSM-II native ReAct loop (`native_hermes` token) |
| OpenHands terminal/file/browser tools | Rust tool registry, workspace tools, browser/session tools, and `company_*` APIs |
| OpenHands conversation wrapper | `agent_runs`, `run_execution_events`, task telemetry, and operator stream events |
| OpenHands sandbox | HSM-II tool sandbox policy, SRT where enabled, Docker/Colima only for local services |
| Snapshot browser tool | `company_snapshot_session_run`, `company_browser_snapshot_capture`, and the native `/snapshots` API |
| GEPA callable wrapper | `POST /api/company/companies/{company_id}/gepa/optimize`, `scripts/meta-harness/*`, eval packs, and skill-promotion contracts |

OpenHands can remain a comparison point, but it is not a dependency, default lane, or required product surface.

## Native Self-Improvement Loop

1. **Capture:** agent-chat and task workers produce traces, run events, artifact grades, and human feedback.
2. **Freeze:** important workflows become snapshot artifacts or fixture packs so evals are reproducible.
3. **Optimize:** GEPA/DSPy-style optimizers mutate prompts, skill instructions, examples, and recovery templates.
4. **Evaluate:** held-out snapshots and eval packs grade artifact quality, evidence, cost, and terminal outcome.
5. **Promote:** only repeated successful traces pass into skills or runtime policy through existing verifier gates.

## What GEPA May Change

- Skill instructions.
- Harness prompt sections.
- Reflection and recovery templates.
- Few-shot examples.
- Context-budget policies.

## What GEPA Must Not Change Directly

- Tool permissions.
- Credentials.
- Company ledger rows.
- Production policies.
- Skill files used by live workers.

Those require a Company OS promotion record, verifier/human approval, and rollback evidence.

## Snapshot Subsystem Shape

Snapshots are Company OS artifacts, not a separate brain:

| Layer | Native surface |
| --- | --- |
| Capture | `company_snapshot_session_run`, `company_browser_snapshot_capture`, workspace/blob artifact, document parse, connector import |
| Store | `company_snapshots` with hash/version metadata; shared memory/blob rows for review and cold storage |
| Serve | `POST/GET /api/company/companies/{company_id}/snapshots`, `GET .../snapshots/{snapshot_id}/replay` |
| Evaluate | eval packs + `scripts/meta-harness/*` |
| Promote | `artifact_grade`, `promotion_gate`, `/promotion-experiments`, trace-skill promotion, runtime-policy deltas |

The snapshot layer exists to make evaluations stable. It should not become another always-on graph or dashboard unless it changes a DRI/operator decision.

## Native Snapshot Service

The first-class snapshot API stores frozen state with hash + version metadata in Postgres:

- `POST /api/company/companies/{company_id}/snapshots`
- `GET /api/company/companies/{company_id}/snapshots`
- `GET /api/company/companies/{company_id}/snapshots/{snapshot_id}`
- `GET /api/company/companies/{company_id}/snapshots/{snapshot_id}/replay`

`company_snapshot_session_run` remains the worker-friendly tool, while the HTTP API is the stable serving boundary for replay, held-out evals, and promotion experiments.

## GEPA Service Bridge

`POST /api/company/companies/{company_id}/gepa/optimize` is the Company OS-owned optimizer boundary. It calls `HSM_GEPA_SERVICE_URL/optimize` when configured and otherwise fails closed with the local `hsm_gepa` / meta-harness fallback.

## Operator Bar

The harness is economically useful only when it produces:

- a decision-changing artifact,
- evidence that fits the work-mode budget,
- a terminal outcome,
- a clear owner/DRI or human escalation when stakes require it,
- and a promotion decision grounded in repeated success.

If it only creates more traces, dashboards, or agent activity, it is not Company OS product value.
