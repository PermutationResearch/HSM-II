# Company OS runtime guardrails

Company OS resolves runtime controls at existing execution seams rather than
adding a second agent runtime. The target authority chain is:

```text
constitutional and deployment ceilings
  -> active company RuntimePolicy
  -> task/workflow declarations
  -> immutable run capability grant
  -> admitted, digest-addressed run contract
```

Later layers may narrow authority. Browser preferences, model output, tool
arguments, and project files cannot widen it. RuntimePolicy activation remains
the only company-policy writer; runtime modules consume typed policy slices.

## Stream-time rule intervention

An authenticated operator can narrow or redirect the subsequent activity of a
currently streaming run through the existing runtime-control endpoint:

```text
POST /api/company/companies/{company_id}/agent-runs/{run_id}/control
operation: intervene_rules
capability: run:rule_intervention
```

The payload is a versioned `hsm.company_os.stream_rule_intervention.v1`
contract with `mode` (`append` or `replace`), `expected_revision`, one or more
bounded `rules`, and a non-empty audit `reason`. `replace` supersedes earlier
stream-time interventions only; it does not rewrite the immutable admission
prompt, grant tools, expand budgets, or override higher-authority policy.

Interventions share the live worker's ordered input boundary with ordinary
steering. The host checks the optimistic revision before enqueueing and advances
it only after a successful write to the worker's stdin. A failed write, closed
worker, canceled queued input, or dropped message yields a refusal without an
applied receipt. Successful responses use status `delivered` and retain the
redacted rule set and reason, intervention digest, and delivered revision. This
transport acknowledgment does not establish that the model attended to or
complied with the rules. The MCP surface exposes the same operation and requires
explicit confirmation because changing an active run is an effectful action.

This is deliberately stream-scoped. It affects activity after the ordered
delivery point; bytes or external effects already emitted cannot be recalled.
Workers without a real mid-run input mode return a typed refusal instead of a
false success.

## Model-specific edit-format selection

Every coding-worker manifest derives a deterministic
`hsm.company_os.edit_format_selection.v1` receipt from the run's immutable
`HostModelBinding`. Codex-family model ids select `apply_patch`, Claude-family
ids select `str_replace`, and unknown families select the explicit
`hashline_anchored` fallback. The receipt includes the selector version,
binding digest, optional compatible caller request, reason, selection digest,
and the fixed publication backend `governed_hashline`.

This selection changes model-facing syntax, not authority. A caller may repeat
the selected format as an assertion, but a contradictory override fails
closed. The vendor CLI shim validates the receipt and prepends the selected
format contract to the actual prompt delivered to the bound model. The prompt
forbids native file mutators and directs publication through the executor's
`tools.call("edit", …)` seam. That seam still acquires the file lease,
synthesizes the minimal Hashline anchors, revalidates digest, generation, and
fence, publishes atomically, and records the existing edit receipt. No model
family can select raw filesystem publication.

The selector contract and deterministic tests live in
`src/company_os/edit_format_selection.rs` and
`tests/model_specific_edit_format.rs`; manifest wiring lives in
`src/company_os/coding_worker_runtime.rs`, and model-facing consumption is in
`services/vendor-cli-shim/src/index.ts`.

## Implemented provider-resilience slice

The portable provider router lives in
`crates/hsm-agent-transport/src/route.rs`. It preserves the configured provider
order while making reversion explicit:

- `next_request` starts every logical request at the first eligible provider;
- `sticky` starts later requests at the last provider that returned a validated
  response, then follows the configured circular order;
- host/model governance may narrow eligible providers but cannot introduce or
  reorder them;
- duplicate slots for one provider share the same process-local concurrency
  pool.

The production `LlmClient` deployment adapter accepts:

| Variable | Meaning | Default |
|---|---|---|
| `HSM_LLM_PROVIDER_REVERSION` | `next_request` or `sticky` | `next_request` |
| `HSM_LLM_PROVIDER_MAX_CONCURRENCY` | Default in-process permit count per provider | `8` |
| `HSM_LLM_PROVIDER_CONCURRENCY` | Comma-separated overrides such as `openai=4,anthropic=2` | none |
| `HSM_LLM_STREAM_FIRST_EVENT_TIMEOUT_MS` | Time to the first decoded semantic stream event | `30000` |
| `HSM_LLM_STREAM_IDLE_TIMEOUT_MS` | Maximum gap between decoded semantic stream events | `60000` |

Configuration is validated fail-closed. Watchdog limits must be 1 ms through
10 minutes; provider concurrency must be 1 through 1024. A provider permit is
held for one actual non-streaming attempt, not during retry backoff. Streaming
holds its permit through the body lifetime. A stream that fails before its
first semantic event may fall through to the next provider because no output
has escaped; after output begins, an idle watchdog emits an error rather than
silently switching providers mid-response.

Retry count and delay remain controlled by `HSM_LLM_MAX_RETRIES` and
`HSM_LLM_RETRY_MAX_MS`, now with deployment ceilings of 20 retries and 120
seconds. Provider `Retry-After` is clamped by both its 60-second trust ceiling
and the configured maximum delay. The declared `RetryPolicy` now owns attempt
counting as well as the backoff schedule.

The runtime composition projector includes the effective non-secret provider
guardrails. Because admitted runs already carry the runtime-composition digest,
the provider guardrail configuration participates in run evidence without
creating a new configuration writer.

Company Memory admission also enforces an aggregate persisted-memory ceiling.
The check is transaction-scoped and serializes per company, so concurrent
writes cannot each pass against the same stale usage total. The default is
64 MiB; deployments may lower or raise it with
`HSM_COMPANY_STORAGE_BUDGET_BYTES`. A rejected admission remains a durable
memory refusal rather than silently dropping the write.

## Implemented transport guardrails

`crates/hsm-agent-transport` also provides:

- a progress-aware tool-loop guard that refuses a fourth identical call only
  when its result digest is also unchanged, repeated failed calls, and short
  oscillating call/result cycles before another tool effect is admitted;
- trusted tool-name exemptions, never model-supplied exemptions;
- full-result persistence before model projection;
- UTF-8-safe head/tail previews with the omitted byte count, digest, size, and
  private locator.

The existing transport retains its independent hard ceilings for model calls,
tool calls per response, prompt bytes, provider attempts, and context-managed
tool output.

## Live evidence projection and economic compaction

Company OS agent chat maps the sealed `require_read_receipts` guardrail to the
verified evidence-receipt projection. Large outputs remain exact in the
governed spill store; the model sees only independently verified exact quotes,
digest, size, status, and locator. The live reducer is deterministic and
zero-provider-cost. Reducer proposals are advisory, credential-shaped output
never reaches the reducer, and verification fails back to the bounded preview.

AgentChat installs no compaction. Its history is the thread's summary-tree
memory (OptChat), rendered into the turn's prompt as a view that covers every
message; the model opens lines with `chat_zoom` / `chat_date`. The executor
gets no restored transcript, no deferred-compaction lane and no
microcompaction; only the receipted per-output truncation and the hard-window
trim remain. See [CHAT_MEMORY.md](CHAT_MEMORY.md). The `HSM_COMPACTION_*`
economic knobs that drove the removed AgentChat lane no longer exist.

### Measured prompt-cache route

The default OpenRouter free route reported zero cached tokens in the September
2026 synthetic repeated-request probe. On the same configured OpenRouter
account, pinned `openai/gpt-4.1-mini` reported 2,432 cached input tokens on
the repeated 2,506-token request and a provider cost of $0.0002776 instead of
$0.0010072 for the cold request. This is one probe, not a fleet savings rate;
its [credential-free record](evidence/runs/provider_cache_probe_gpt41mini_20260927.json)
contains the exact prefix digests and timing.

An operator can opt into that **paid** pinned route with
`HSM_COMPANY_OS_MODEL_PRESET=cache bash scripts/company-os-up.sh`. The preset
sets all three model-routing lanes to the same model after dotenv loading;
existing gateway spend caps still apply. `HSM_OPENROUTER_CACHE_MODEL` can name
another pinned paid model, but its cache behavior needs a fresh provider probe.
The launcher never assumes a positive cache-hit ratio from this one test.
Zeron's Company OS model picker also offers `GPT-4.1 mini · paid cache route`
as an explicit choice alongside its default free policy route. Zeron sends that
selection through its governed OMP/OpenRouter broker as
`openrouter/openai/gpt-4.1-mini`; the provider model is
`openai/gpt-4.1-mini`. The synthetic hit does not establish a Zeron turn hit
rate, and the installed desktop must be rebuilt and updated to show the choice.

## Finite model-gateway ceilings (2026-09-15)

The model gateway (`src/company_os/model_gateway.rs`) resolves four ceilings
per company: daily and monthly spend caps, thread turns, and completion tokens
per run. Each is read from `company_llm_gateway_policy`, then from
`HSM_GATEWAY_DEFAULT_*`, and an absent value is treated as **unbounded**. No
API, Console, or CLI path writes `company_llm_gateway_policy`; only an operator
with SQL can. Measured on the operating database on 2026-09-15: 139 companies,
0 gateway policy rows, and all four environment defaults empty, so every
company ran with no spend, turn, or token ceiling. That is the concrete case
behind finding PGR-008 in the
[platform-grade review](PLATFORM_GRADE_REVIEW_2026-09-15.md).

Finite defaults now come from every supported launch path, each overridable by
a larger explicit value:

| Ceiling | Default | Where it is set |
|---|---:|---|
| `HSM_GATEWAY_DEFAULT_DAILY_SPEND_CAP_USD` | 25 | `install.sh` `.env`, `docker-compose.company-os.yml`, `scripts/company-os-up.sh` |
| `HSM_GATEWAY_DEFAULT_MONTHLY_SPEND_CAP_USD` | 250 | same |
| `HSM_GATEWAY_DEFAULT_MAX_THREAD_TURNS` | 200 | same |
| `HSM_GATEWAY_DEFAULT_MAX_COMPLETION_TOKENS_PER_RUN` | 200000 | same |
| `HSM_LLM_PRICE_PER_1K_OUTPUT_TOKENS_USD` | 0.002 | same; a planning price, replace with the model's real output price. Unset refuses paid work at gateway admission; `0` declares a free tier |

These are platform worst-user defaults, not service objectives or price
commitments; a company that needs more gets an explicit gateway policy row or
a larger value in its `.env`. `scripts/company-os-companion-install.test.mjs`
and `scripts/company-os-credential-install.test.mjs` hold every generated
`.env` and the Compose file to finite values.

The gateway itself now carries the same values as `PLATFORM_DEFAULT_*`
constants in `src/company_os/model_gateway.rs`: `resolve_ceiling` takes the
company policy row, then the environment default, then the platform default,
and ignores non-positive values at every layer (a zero cap is the kill
switch's job, not a ceiling). Every install profile writes the same numbers so
the environment and the binary agree. Verification on 2026-09-15:
`cargo check --lib` passes; the three unit tests in that module were **not
executed** because the root test link needs 24 GiB free and the host had
about 5 GiB. Run `bash scripts/cargo-reliable.sh test --lib model_gateway::tests`
once disk allows.

### Per-agent monthly budget default (2026-09-30)

`company_agents.budget_monthly_cents` is nullable, and the hard-stop sites
(`agent_hooks` cost admission, `paperclip_parity::enforce_resolved_agent_monthly_budget`,
claim eligibility) used to read NULL or `0` as "no cap". They now share
`spend_identity::resolve_agent_monthly_cap`: the agent's own positive budget,
then `company_llm_gateway_policy.agent_default_monthly_budget_cents`, then
`HSM_AGENT_DEFAULT_MONTHLY_BUDGET_CENTS`, then the platform default of 25000
cents ($250, equal to the gateway monthly cap). NULL, zero, and negative are all
"unset" and inherit; none disables the cap. Migration
`20261001030500__company_agent_default_monthly_budget.sql` adds the column. No
API writes it yet; an operator sets it with SQL. Unit tests for the resolution
order are in `spend_identity`; the three `agent_hooks` `#[sqlx::test]` cases were
written without being run.

Two admission defaults were closed on the same day after the authority and
agent-governance review (findings AG-1 and AG-2 in
[AUTHORITY_AND_AGENT_GOVERNANCE_REVIEW_2026-09-15.md](AUTHORITY_AND_AGENT_GOVERNANCE_REVIEW_2026-09-15.md)):

- `company_capacity::admission_refusal` now answers `capacity_policy_missing`
  when a company has no `company_autonomy_policies` row, and the native-worker,
  external-adapter, and auto-dispatch writers refuse on it, matching the claim
  lane. Before, those three writers treated a missing row as "no fence".
- `spend::estimate_cost_usd` has no `$0` default any more; an unset price is
  unresolved, the gateway refuses to enter a paid scope
  (`enter_company_llm_scope`), and the spend recorder refuses to write an
  unpriced row.

Both pass `cargo check --lib`; their unit tests are written but unexecuted
until the root test link can run.

The sealed deployment layer also has finite fail-safe ceilings when no company
or task policy narrows it: 32 model requests, 48 provider attempts, 128 tool
calls, 1,000,000 total tokens, 30 minutes, 8 subagents, recursion depth 3, and
USD 25 spend per run. These are safety maxima, not recommended task budgets;
later layers may only narrow them. Independently, the server-side effect
classifier always requires human approval for model-authored `code_execution`,
even when a tool descriptor incorrectly asks for `approval:none`.

Governed writer (2026-09-30, branch `fix/company-os-review-p0s`):
`PUT /api/company/companies/:company_id/admission-control/llm-gateway-policy`
sets `llm_kill_switch` and the four ceilings. It is owner/admin only, takes the
`company_os:policy` authority lock, and writes an
`authored_llm_gateway_policy_configured` governance receipt carrying the
operator's reason and the before/after rows in the same transaction. An
omitted ceiling is stored as NULL, which falls back to the environment and then
the platform default; it never means unbounded. The route does not change
`openrouter_key_mode`. `GET` on the same path returns the stored row. Until
this route existed, the paragraph at the top of this section held: only raw SQL
could write the table.

Still open, in order:

1. Execute the gateway unit tests above and add a live `sqlx::test` that
   proves an unconfigured company is refused at the platform daily cap.
2. The counters still outside the sealed run budget: artifact bytes,
   retention, and queue depth, which slice 5 below owns.

### Projected spend and the degradation ladder (2026-10-13)

The caps above compare spend already recorded against a ceiling, so a call
admitted just under a cap could land well past it. Every governed provider
call now also prices the call it is about to make, in
`acquire_active_provider_capacity` (`src/company_os/model_gateway.rs`), under
the same company budget lock:

- **Projection.** Estimated prompt tokens (the model's token counter over the
  prompt bytes) at the model's input rate, plus the request's output bound at
  the output rate. A request without `max_tokens` is projected at 4,096 output
  tokens; that is a pricing assumption, not a cap. Prices come from the
  `model_pricing` row (`openrouter/` prefix stripped), then the global
  `HSM_LLM_PRICE_PER_1K_OUTPUT_TOKENS_USD` (output only). Ollama/local calls
  price at zero. With no price at all the projection is skipped; scope entry
  already refuses paid work in that state.
- **Headroom.** The tightest of: company day, company month, the run tree's
  ceiling when one is set, and an opt-in per-run cap
  `HSM_GATEWAY_RUN_PROJECTED_CAP_USD` (unset means no per-run cap), measured
  on the run's own recorded `llm_gateway_events` cost.
- **Refusal.** Projected cost above that headroom refuses the call with a
  `company_llm_budget.refused` receipt whose `reason_code` is
  `projected_daily_spend_cap`, `projected_monthly_spend_cap`,
  `projected_run_tree_ceiling`, or `projected_run_spend_cap`, carrying the
  model, price source, token volumes, projected cost, and remaining headroom.

**Degradation ladder.** `HSM_GATEWAY_DEGRADATION_LADDER` lists models from most
to least expensive, for example
`anthropic/claude-opus-5,anthropic/claude-sonnet-5,qwen3:8b` (a bare tag is a
local Ollama model). Before a worker-lane cloud chat turn
(`OllamaClient::chat_turns`), `plan_active_spend_step_down` checks whether the
call fits; if not, it picks the first rung that is strictly cheaper for the
same usage and fits the headroom, and writes a `company_llm_budget.degraded`
receipt (from/to model, price sources, projected costs, limiting ceiling).
The cheaper turn runs under a derived binding and is re-checked by capacity
acquisition. No rung fits: the call is refused as above.

Who may step down:

| Call | Step-down |
|---|---|
| No host binding | yes, stays unbound |
| `company_adopted_fallback` binding (unattended worker) | yes, under `HostModelBinding::spend_degraded`: `model`/`requested_model` stay the adopted model, `effective_model` is the rung, `fallback_reason` names the degradation. Never valid as an admission snapshot |
| Attended host binding (Codex, Claude, Zeron, terminal; `fallback_policy: deny`) | no, refused |

Limits of this slice:

- Only `OllamaClient::chat_turns` plans a step-down. `LlmClient`, the agent
  transport adapter, and `OllamaClient::generate` get the projected refusal
  but not the ladder.
- A local rung needs the `ollama-provider` feature; without it the
  stepped-down turn fails with the existing "not compiled" fallback.
- There is no cache rung. The opt-in exact-request eval cache
  (`HSM_EVAL_CACHE_DIR`) is already consulted before every `LlmClient` call;
  a cache that answers a different request would serve a wrong answer, so
  none is added.
- Gateway cost rows land after a call completes, so concurrent in-flight calls
  are not yet in the recorded spend the projection adds to.

## Existing canonical controls to preserve

| Control | Canonical owner |
|---|---|
| Context window, compaction threshold, output cap, semantic compaction gate | `crates/hsm-agent-context` |
| Crash-safe tool admission and replay | `ToolExecutionJournal` in `crates/hsm-agent-transport` |
| Deferred/on-demand tool schemas | `crates/hsm-agent-tools/src/tool_search.rs` |
| Company tool authority, effects, approvals, and receipts | `src/tools/registry.rs` and `src/company_os/tool_catalog.rs` |
| Company/task capacity and spend | `src/company_os/admission_control.rs` and `company_capacity.rs` |
| Subagent depth, roles, lanes, and grants | `src/company_os/subagent_delegation.rs` |
| Seen-line freshness, generation, digest, and lease fencing | `crates/hsm-hashline` and Company OS workspace hashline adapters |

These modules should consume admitted policy slices. They should not be
reimplemented inside a general-purpose guardrail dispatcher.

## Remaining convergence slices

1. Seal a versioned effective guardrail contract during Company OS run
   admission. Resolve numerical ceilings by minimum, allowed sets by
   intersection, and deny over allow. Persist its digest and source references.
2. Compile exact per-tool `allow`, `prompt`, or `deny` decisions into that
   contract and bind approval revalidation immediately before execution.
3. Move context thresholds from deployment/build defaults into the sealed
   contract while preserving the existing semantic compaction gate.
4. Implement transcript projection that supersedes only exact versioned stale
   reads and elides only explicitly ephemeral, unconsumed results. Raw journal
   evidence remains immutable.
5. Extend the durable run-budget owner to artifact bytes, retention, and queue
   depth; request, attempt, tool, token, wall-time, effort, subagent, recursion,
   and spend already have sealed ceilings.
6. Replace process-local provider permits with tenant/provider/model-scoped
   leased capacity when Company OS runs across multiple server instances.
7. Generalize deferred tool discovery across native worker and catalog tools,
   while keeping activation distinct from execution authorization.
8. Require read receipts for edited ranges and refuse generated-file edits
   before writing unless a trusted generator path or governed approval applies.

Each slice requires focused interface tests and runtime receipts before it can
become an active RuntimePolicy field. Eval and meta-harness configurations may
produce candidates, but they do not activate live behavior directly.
