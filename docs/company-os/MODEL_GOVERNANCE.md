# Model governance: swap-parity gate (Choice) + cost-aware selection (Cost)

Both features hang off one thing the company owns — its **eval scores**, its
definition of "good" ([company_eval_runs] attributed to a `model_id`). That is
the portable "veteran" capability; models are interchangeable beneath it. Code:
[model_governance.rs](../../src/company_os/model_governance.rs), migration
`20260713100000__model_governance.sql`.

## Choice — you cannot adopt a model that regresses your evals

- `POST /api/company/companies/:id/models/adopt {model_id, baseline_model?, force?}`
  runs `evaluate_swap_parity(candidate, baseline)`: it compares the candidate's
  latest eval mean-score to the incumbent's. Adoption is **blocked** when the
  candidate regresses beyond `HSM_MODEL_PARITY_TOLERANCE` (default 0.05) **or has
  no eval evidence at all** (fail-closed). `force=true` overrides and is recorded.
- The adopted model is stored in `company_active_model` — a ledger row, so "what
  the company runs on" is a query, model-independent. Every evaluation writes a
  `model_parity_verdicts` row and a `system`-origin governance receipt.
- `GET /models/active`, `GET /models/parity`, `POST /models/parity-check` expose
  the state and let you dry-run a candidate.
- **Runtime:** with `HSM_USE_COMPANY_ACTIVE_MODEL=1`, auto-dispatch routes each
  run to the adopted model (`resolve_runtime_model` → `agent.llm.set_model`), so
  the parity-gated choice actually drives execution.

### Where the eval evidence comes from
- The external eval-pack harness (writes `company_eval_runs`), or
- `POST /models/parity-probe {model_id}` — a **bounded in-process probe** that
  runs the company's `answer_keywords` eval packs as raw completions through the
  candidate model and scores keyword coverage (the one scorer faithfully
  computable from raw output), writing a `company_eval_runs` row tagged with the
  model. `HSM_MODEL_PARITY_PROBE=0` disables. Agent-level scorers
  (tool_sequence/task_state) still require the full harness — the probe is a
  fast-path, not a replacement.

## Cost — the cheapest model that still clears your quality bar

- `GET /models/recommend-cost-effective?floor=0.7` returns the cheapest model
  (by blended `$/Mtok`, completion weighted 3:1) that has an eval score **≥
  floor**. Models with no eval evidence are ineligible — you never auto-route to
  a model you haven't measured.
- Prices live in `model_pricing` (seeded with common OpenRouter models). Realized
  per-model cost is also queryable from `llm_gateway_events(model, cost_usd,
  total_tokens)` and can refresh those rows.

## How they compose

`recommend-cost-effective` proposes the cheapest qualifying model → `adopt`
re-verifies it doesn't regress vs the incumbent → `company_active_model` records
it → runtime routes to it. Cost picks the candidate; Choice guarantees the swap
is safe. Neither trains model weights — this is selection and gating over frozen
models.

## Invariants
- Fail-closed: no eval evidence ⇒ adoption blocked, selection excludes the model.
- Every internal receipt sets `origin='system'` (table defaults to `external`;
  see [[ATG_TASK_GRAPH]]).
- High-impact model swaps are auditable: every verdict + adoption is a receipt.

[company_eval_runs]: ../../migrations/20260518000000__company_eval_runs.sql
