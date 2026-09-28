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

## Host affinity — who actually generates the tokens

Model choice and execution authority are separate:

- In Codex or Claude companion mode, the connected host is the callable model
  adapter. Company OS supplies governed tools and keeps native model execution
  disabled; it must not redirect the turn through the server's provider order.
- Company OS Desktop provider runs snapshot the selected provider/model during the existing
  `agent-runs` admission. Company OS derives `model_source` itself:
  `ledger_adopted` when it matches `company_active_model`, `host_named` for an
  ordinary picker choice, or `host_default` when the admitted adapter retains
  its own active selection. Callers cannot rewrite that snapshot with run
  patches.
- Direct Company OS ACP launches receive an immutable
  `HSM_ACP_VERIFIED_HOST_MODEL_BINDING` handoff. Its `effective_model` is the
  only authority; `HSM_ACP_VERIFIED_MODEL` and `--model` are optional
  consistency assertions and a contradiction fails before provider startup.
  A missing binding always refuses, including when an ambient or explicit
  model name is present.
- Unattended work has no callable Codex/Claude session merely because an MCP
  client name is known. It must use an explicit company fallback/adopted model
  whose provider adapter is configured, or remain queued/refused. Model
  identity alone is never treated as a credential or callback.

`model_source` is provenance, not evidence eligibility. Only parity-gated
`ledger_adopted` output may become model-quality evidence; ordinary host-picked
output can execute work but must not silently seed swap-parity measurements.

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
- Retrieval-heavy lanes need full attention: do not adopt a sliding-window
  or linearized (post-trained linear-attention) local model for any lane that
  does retrieval, needle-in-haystack, or long-context reasoning. Evidence:
  arXiv:2608.28444 — the winning training-free SWA variant recovered under 20%
  of baseline NIAH accuracy; see
  `evidence/COMPACTION_WINDOW_BENCHMARK.md`.

## HostModelBinding (P0 runtime contract)

Every model-aware run admission carries an immutable
`hsm.company_os.host_model_binding.v1` object in `agent_runs.meta`:

- `provider`, `model`, and `effective_model` identify the selected adapter;
- `source` is one of `codex_host`, `claude_host`, `zeron_selected` (the legacy
  wire value for a Company OS Desktop selection), or `company_adopted_fallback`;
- `attestation` is a non-secret authority/reference pair;
- `fallback_policy` is `deny` for an attended host and `company_adopted` only
  for the parity-gated Company fallback, with a required `fallback_reason`.

Codex and Claude host bindings are accepted only with matching provider and
attestation authorities. Company OS Desktop bindings preserve the provider and
model selected in the broker-backed OMP, Pi, or OpenRouter adapter. A bare `model`, `provider`, or `model_source`
field is rejected for worker/unattended admissions; it is not model authority.
Attended hosts may attach the binding after run creation through the
authenticated `POST …/agent-runs/:run_id/host-model-binding` handoff. The
handoff is digest-bound to the run and host session; the first binding wins and
subsequent contradictory handoffs fail closed.

The authenticated `set_model` runtime control is a bounded request to the
already-attending host for its **next turn**. It must carry the same host source
and attestation authority as the current run; it never rewrites the immutable
run binding. The host must admit the changed model as a new turn/run snapshot
before Company OS will accept model-aware execution receipts for it.
Run metadata patches strip the binding and its duplicated affinity fields, so a
model change requires a new run/turn admission.

The same immutable binding drives the versioned model-specific edit selector.
Known Codex and Claude model families receive their preferred model-facing
syntax; unknown families receive an explicit Hashline-anchored fallback. The
selection and binding digests are copied into the coding-worker manifest and
validated by the vendor shim before launch. This is presentation affinity, not
mutation authority: every profile is normalized into the existing governed
`edit` call and lease/fence/digest/Hashline publication boundary, and an
incompatible caller override is refused.

Run execution receipts project requested/effective model, provider, source,
fallback reason, token usage, cost, and the complete non-secret binding into
typed columns plus the original payload. The versioned runtime event/control
contracts live in `src/company_os/runtime_event.rs` and
`src/company_os/runtime_control_protocol.rs`; unsupported controls must return
a typed refusal rather than silently falling back.

Rich events may be appended without downgrading through
`POST …/agent-runs/:run_id/execution-events/v2`; the legacy execution-events
route remains a compatibility projection. `inspect_context` and `mcp_status`
and `permission_preview` are bounded read-only controls; permission previews
return a server-computed input digest plus scope/source/reason/expiry and
temporary/permanent provenance. Interrupt, queued-input cancellation, live
model changes, rewind application, task stop, connector mutation, and
elicitation effects remain explicitly refused until a provider-bound executor
is present.

[company_eval_runs]: ../../migrations/20260518000000__company_eval_runs.sql
