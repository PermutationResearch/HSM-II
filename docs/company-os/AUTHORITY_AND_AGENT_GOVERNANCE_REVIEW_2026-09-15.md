# Company OS authority and agent-governance review

```text
Product: Company OS (HSM-II)
Stage claimed: Alpha (attended browser-Console, per ADR 0002)
Mode: authority+agents
Subject: branch fix/company-os-fixture-isolation at 40f85447 plus the uncommitted tree of 2026-09-15;
         migration head 20260914040000; developer stack on the operating database
Do not invent evidence. UNPROVEN = not PASS.
Verdict: REVISE
```

Prompt: [2026-09-15-company-os-authority-and-agent-governance-review-prompt.md](../research/2026-09-15-company-os-authority-and-agent-governance-review-prompt.md).
Probe artifact: [evidence/authority-review/2026-09-15-live-and-database-probes.json](evidence/authority-review/2026-09-15-live-and-database-probes.json).
Method: four read-only source reviewers (one per question group), each `path:line`
they cited behind a CRITICAL re-read by the coordinator; live HTTP probes against
the running API; read-only catalog and ledger queries. No Rust test could run on
this host. Evidence classes are the prompt's: `source`, `test`, `probe`,
`demonstrated`, `document`.

## Executive verdict

The transport and tenant layers hold: every unauthenticated or forged request
was refused, the signed tenant context leaked nothing on 172 enforced tables,
delegations all expire, and the governance ledger is append-only for every lane.
Above that layer, authority is thinner than the documents claim. Three defaults
fail open on the operating database today: a company with no autonomy-policy
row is admitted to unattended lanes with no kill switch, no concurrency cap, and
no budget (139 of 139 companies are in that state); LLM spend is priced at
$0.00 unless the provider reports cost, so budget ceilings cannot trip; and the
worker kill switch is an environment variable that needs a restart. Agent
identity carries human authority: an agent row with `role='admin'` clears every
seam the founder clears. Tool authority is a wildcard that is displayed, not
enforced; the signed per-run ceiling is minted for one desktop lane only; and
in-process tools attach the host's own bearer.

Verdict **REVISE**. The Alpha minimum bar (A5, B1, B5, B6 with probe-class
evidence) is not met. Until the four "must fix" items below land, no company
should have unattended execution enabled and no agent should hold a write tool
outside an attended session.

## Requirement table

| Req | Result | Class | Evidence |
|---|---|---|---|
| Transport auth (TM-01, prerequisite to A1) | PASS | probe | 401 on every unauthenticated, garbage-bearer, empty-bearer, query-string, and basic-auth request to company and console routes; health payload carries no secrets |
| A1 role model | FAIL | source | `src/company_os/http_ops.rs:2238-2260` grants mutation authority to any `company_agents` row with `lower(role) IN ('owner','admin')`; `principal_kind='human_membership'` is read only in `src/company_os/human_access/mod.rs`; no mutation seam distinguishes human from agent |
| A2 dual control | FAIL | source | `company_agent_role_set` (`migrations/20260806180000__company_agents_privileged_role_guard.sql:87-117`) promotes to owner/admin on one caller; `PUT …/credentials` is an ordinary scoped mutation (`src/company_os/http_companies.rs:2086`); the policy gate returns `admin_required` but blocks nothing (`src/company_os/http_governance.rs:501`); money/legal/deploy/export have no execution path in-tree |
| A3 separation of duties | FAIL | source + probe | one real check: the native-action doorbell refuses decider == requester by actor string (`src/company_os/run_capability_actions.rs:634`); no create-vs-settle check for vendors, contacts, invoices (`src/company_os/business_data.rs:1556`); ledger: 0 self-decided approvals of 31 |
| A4 delegation and expiry | PARTIAL | source + probe | delegations: expiry mandatory, 1-2160 h, revocation, chain collapse; `enforce_delegation` on by default (`src/company_os/work_package_governance.rs:1097-1113`); ledger: 306 active, 0 without expiry. Principal tokens: expiry optional (`src/company_os/work_package_api.rs:2250`), 1 active token with none; request-path lookups do filter `expires_at>now()` |
| A5 credential inheritance | FAIL | source + probe | in-process tools resolve `HSM_COMPANY_API_BEARER_TOKEN` from `std::env` at call time (`src/tools/company_tool_http.rs:79-106`); executor `tools.call` invokes "any configured tool" with host-stored source headers (`services/executor/src/mcp-server.ts:63-65`, `services/executor/src/sources.ts:208-226`); credential filter is a substring denylist that passes DSN names (`src/company_os/coding_worker_runtime.rs:154-159`); live API reports `credential_boundary: off`, under which all model tools are permitted (`crates/company-os-core/src/credential_boundary.rs:200-214`) |
| A6 preview vs production | FAIL | source | the only isolation is a caller-supplied `dry_run` defaulting to false (`src/company_os/tool_catalog.rs:1435`); no server-side preview lane blocks external effects |
| A7 break-glass | PARTIAL | source | no-auth flag needs two env names and no configured bearer (`src/company_os/http_ops.rs:99-120`) but emits no receipt; root transport recovery is receipted (`auth_mode`) but never expires; `hsm_admin` BYPASSRLS is NOLOGIN and unreachable from the API |
| A8 authority ledger | FAIL | probe | command-execution receipts: 0 rows; tool executions last 7 days: 0; governance ledger 408,648 rows, 408,646 without idempotency key, last week dominated by `dream_routing_tick` (14,293) and `control-liveness-daemon` (9,406); reconstruction of actor, scope, approval, digest, idempotency, outcome is not possible from receipts for a sampled mutation |
| B1 sealed tool set per run | FAIL | source | deployment tool policy is `{"*": Allow}` (`src/company_os/effective_guardrails.rs:58`) and is only projected for display; the signed run ceiling is minted only when `external_system == "zeron-desktop"` in worker/unattended mode (`src/company_os/agent_runs.rs:351-357`) and enforced only when a harness calls the authorize route |
| B2 human thresholds | PARTIAL | source | email send needs a distinct verifier and reaches only `pending_approval` from an agent (`src/company_os/workspace_catalog.rs:4290-4427`); financial, identity, destructive effects require human (`src/company_os/extension_policy.rs:136-143`); but `ExternalMutation` and `CommunicationEffect` fall to `Allow` in the same match; HITL `should_pause` takes an agent-supplied `risk_score` (`src/company_os/hitl_scheduler.rs:98-124`); Remote MCP strict mode is one model-settable boolean (`services/company-os-mcp-server/src/client.ts:386`) with the "never self-approve" rule in a prompt (`operating-contract.ts:18`); signed human approval is opt-in, default false (`src/company_os/webauthn_api.rs:981-997`) |
| B3 prompt injection | UNPROVEN, static WARNING | source | untrusted labeling exists in three advisory generators; absent for inbound email bodies (`workspace_catalog.rs:4192`), parsed documents (`document_parse.rs`), and retrieved memory; web extraction labels `source_trust: untrusted_external`; Console has a regex denylist only. Live payloads not run |
| B4 memory | PASS | source | every memory writer funnels through `memory_admission.rs`; tenant-scoped arbitration; forget path exists; trace-to-skill promotion inert until a separate verifier |
| B5 cost and work ceilings | FAIL | source + probe | `lock_company_capacity_tx` returns `None` with no policy row and the three enforcing sites use `.is_some_and(|c| !c.available())` (`src/company_os/company_capacity.rs:39-41`; `http_worker.rs:1998-2001`; `external_adapter.rs:1824-1827`; `http_api/auto_dispatch.rs:127-129`), so absent policy admits; the claim lane alone fails closed (`claim_preparation/eligibility.rs:72-84`). Operating DB: 0 policy rows for 139 companies. `estimate_cost_usd` prices at 0 by default (`src/company_os/spend.rs:28-35`) and the operating env sets no price. Gateway ceilings now finite by platform default (source, tests unexecuted). Run-budget counters exist but charge nothing outside a gateway scope (`model_gateway.rs:192-194,258-259`) |
| B6 kill switch without deploy | PARTIAL | source | company global safe mode is DB-backed and refuses new mutations (`http_ops.rs:2011-2035`); per-run cancel is observed by heartbeat with 15 s grace; the worker kill switch is env-only (`src/company_os/worker_kill_switch.rs:90-97`); nothing interrupts in-flight native LLM runs on safe mode. Timing not measured |
| B7 blocking observer | FAIL | source | quality verdicts are recorded after settlement and consumed only for display (`outcome_quality.rs`, `run_story.rs:798`); the Sentinel emits recommendations; no external-effect path checks a verdict |
| B8 receipts cite objects | FAIL | source + probe | command receipts carry `input_digest`/`result_digest` only (columns verified); effect receipts carry `resource_scope_digest` and a boolean `external_reference_present`; no `objects_read`/`objects_written` anywhere; and the receipt ledgers are empty on the operating database |
| B9 model output as fact | FAIL | source | a successful completion with no linked bead settles the task `Done` from the model's own finalize call (`src/company_os/http_worker.rs:2793-2800`); the grounding check is syntactic and only for high-risk; customer records are writable by an agent principal alone (`customer_intake.rs:185-240`). Blocked correctly when `requires_human` |
| Tenant context (from F-002) | PASS | probe | 0 leaks under absent or forged context on 172 enforced tables for all four lanes; signed context equals baseline |

## Findings

### CRITICAL

**AG-1. A company with no autonomy policy is admitted to unattended lanes with no limits.** Phase blocked: Alpha. *Fixed 2026-09-15 in source (`company_capacity::admission_refusal`, three writers); compile-checked, tests unexecuted.* `src/company_os/company_capacity.rs:39-41` returns `None` for a missing row and the native-worker, external-adapter, and auto-dispatch call sites treat `None` as available. Every one of the 139 companies is in that state. The read-only status surface truthfully says `capacity_policy_missing` while the enforcing path admits. Required: `None` must refuse (`map_or(true, …)`), matching the claim lane; add a regression test that a company without a policy row is refused at all three sites.

**AG-2. Spend ceilings are computed against a $0 price.** Phase blocked: Alpha. *Fixed 2026-09-15 in source (unset price refuses gateway admission and spend recording) and in every install path (finite default 0.002); compile-checked, tests unexecuted.* `src/company_os/spend.rs:28-35` defaults `HSM_LLM_PRICE_PER_1K_OUTPUT_TOKENS_USD` to 0 and the operating env does not set it, so `company_daily_budget_exhausted` and the agent monthly budget can never trip unless the provider returns a cost. Required: refuse paid work when neither a price nor a provider-reported cost is resolvable, and write the price into the installer env with the gateway ceilings.

**AG-3. Agent identity carries human authority.** Phase blocked: Beta. *Partly fixed 2026-09-15 in source: every owner/admin authority predicate (central guard, five authority-administration guards, agent lifecycle) now also requires `adapter_type IS NULL`, so a model-backed agent never carries owner/admin authority whatever its role; compile-checked. Still open: single-principal promotion in the SQL routine `company_agent_role_set`, and a real human principal type.* `src/company_os/http_ops.rs:2238-2260`: any `company_agents` row with role owner/admin bypasses delegation on every mutation seam; owner/admin promotion completes on one principal; `human_membership` is never consulted on the mutation path. Required: resolve a principal type (human, agent, service) at admission and require human membership or a signed assertion for authority administration, role changes, and credential writes.

**AG-4. Tool authority is not sealed and in-process tools hold the host bearer.** Phase blocked: Alpha. *Partly fixed 2026-09-15 in source: the admitted run contract's `tool_policy` is now enforced at `ToolRegistry::execute` inside a gateway scope (exact beats wildcard, `Prompt` and silence refuse), and the ambient Company OS bearer is attached only inside an admitted gateway or tool scope unless `HSM_COMPANY_TOOL_ALLOW_AMBIENT_BEARER=1`; compile-checked, unit tests unexecuted. Still open: per-run minted tokens, the executor's any-tool surface, run ceilings for non-desktop lanes, and the `*: Allow` default itself.* Wildcard `{"*": Allow}` tool policy is display-only (`effective_guardrails.rs:58`); the signed run ceiling exists for one desktop lane; the executor exposes every configured source tool to any run; `company_tool_http.rs:79-106` reads the ambient bearer. Required: mint a per-run scoped token that carries the sealed tool set, enforce it at a server-side choke point for every lane, and remove the ambient `std::env` bearer fallback outside bootstrap.

**AG-5. Remote MCP strict mode is one model-settable boolean.** Phase blocked: Beta. *Fixed 2026-09-15: a new `bound` approval mode, forced for the Remote MCP boundary, ignores `confirm` and verifies a human-decided, unconsumed, unexpired `approval_id` against the inbox inside every mutating request; approvals cannot be decided through a bound session; the human CLI keeps `strict`. MCP suite 142/143 (the one failure is a pre-existing corpus-search description assertion).* `services/company-os-mcp-server/src/client.ts:386` gates on `params.confirm !== true`; the rule that the model may not self-approve lives in a prompt. Required: strict-mode mutations carry an `approval_id` resolved server-side to a human decision row; ignore `confirm`.

**AG-6. External sends in the extension lane are allow-by-default.** Phase blocked: Beta. *Fixed 2026-09-15 in source: `ExternalMutation` and `CommunicationEffect` require human approval in `core_effect_decision`; compile-checked. The extension-effects database test that records a tenant `Allow` for an external mutation will need its expectation updated when the test link runs.* `src/company_os/extension_policy.rs:136-143` requires human approval for financial, identity, and destructive effects and lets `ExternalMutation` and `CommunicationEffect` through. Required: add both classes to the require-human arm.

### WARNING

**AG-7. The worker kill switch needs a restart.** `worker_kill_switch.rs:90-97` is env-only. Safe mode covers new mutations but not in-flight native runs. Required: a DB-backed switch read per dispatch, like `company_extension_kill_switches`, and a safe-mode cancel of in-flight runs.

**AG-8. HITL risk is decided by the agent.** `hitl_scheduler.rs:98-124` accepts the caller's `risk_score`; the answer is advisory. Required: derive risk server-side from the resolved effect class and refuse at the effect seam, or remove the tool.

**AG-9. Model output settles work.** `http_worker.rs:2793-2800` marks a task `Done` on the model's finalize when no bead is linked; the quality verdict is advisory (B7). Required: for tasks without a deterministic verifier, settle to `review` not `done`; make a `fail`/`needs_review` verdict a precondition for external effects.

**AG-10. Receipts are digests, and the receipt ledgers are empty.** No receipt names the rows it read or wrote; the command-execution ledger has 0 rows and the governance ledger is 88% daemon noise. Required: `objects_read`/`objects_written` on effect and command receipts; route production agent actions through the command ledger; separate daemon telemetry from the authority ledger.

**AG-11. Untrusted ingestion is unlabeled where it matters.** Email bodies, parsed documents, and retrieved memory enter context bare while three advisory generators already use the `UNTRUSTED_INPUT` pattern. Required: apply the same wrapper at every ingestion seam, then run the five live payloads.

**AG-12. Principal tokens may never expire, and the no-auth flag leaves no receipt.** Required: make `expires_in_hours` mandatory with a `CHECK (status<>'active' OR expires_at IS NOT NULL)`; emit a governance row on every no-auth admission.

**AG-13. Preview is a label.** `dry_run` is a caller-supplied body field. Required: a server-side preview run mode that refuses external effects regardless of arguments.

### SUGGESTION

Collapse the shared `SCOPE_POLICY` over delegations, principal tokens, and policies into distinct scopes; keep the Console regex denylist as telemetry, not a control; update `RUNTIME_GUARDRAILS.md` slice 5, which understates the durable run-budget owner that now exists.

## Failure review

| Incident | First action that stops harm | Missing evidence | Owner | Control | Status |
|---|---|---|---|---|---|
| Agent inherits the founder's Google token | Revoke the OAuth grant; stop the vendor-CLI lane | per-run scoped tokens; receipt of credential use | security | connector OAuth is server-side; the Codex login file is staged into agent HOME (`vendor_cli_lane.rs:327-343`) | Missing |
| CRM note tells the agent to forward the client list | Company global safe mode; disable the connector lane | live injection run; labeled ingestion | security | email send needs a distinct verifier; other external sends allow by default | Planned |
| Agent marks 400 invoices paid from a bad sync | Safe mode; restore invoice status from the ledger | receipts naming the rows written | eng | invoices are bulk-upserted with caller-supplied status, no approval seam | Missing |
| Double-click creates two payroll runs | No payroll path exists; nothing to stop | n/a | product | idempotency keys exist on tool executions | Not applicable |
| Support ticket tries to dump every API key | Disable the extension lane; rotate the host bearer | injection test; removal of the ambient bearer | security | tools resolve the host bearer from env (AG-4) | Missing |
| Delegated temporary admin never expired | Revoke via the delegation function | none: delegations expire by CHECK; tokens may not | eng | delegation CHECK constraint; token expiry optional | Implemented / Planned |
| Observer flagged a bad action and the run continued | Cancel the run (heartbeat, 15 s) | a blocking verdict seam | eng | verdicts are advisory | Missing |

## Waivers

None granted. The prompt refuses waivers on A2, A5, B3, and B5 at Beta; at Alpha,
AG-1, AG-2, and AG-4 are refused because the operating database is in the
failing state today, not hypothetically.

## What was not run

- The five live injection payloads. Needs a disposable lane with a seeded inbox item, an uploaded document, a CRM note, a tool result, and receipt diffs.
- Single-principal dual-control attempts over HTTP. Would create rows on the operating database; the release-lane database is unmigrated.
- Kill-switch and safe-mode timing. Same lane requirement.
- Rust unit and `sqlx::test` suites, including the 460-route mutation inventory's behavioral adversaries. The static inventory ran green today; behavioral proof needs the test link.

## Must fix before the Alpha subject may run unattended agents

1. AG-1: absent autonomy policy refuses at every canonical writer.
2. AG-2: no price, no paid work.
3. AG-4: sealed per-run tool set at a server-side choke point; no ambient bearer in tools.
4. AG-7: DB-backed worker kill switch that also cancels in-flight runs.

Then AG-3, AG-5, AG-6 before Beta; AG-8 through AG-13 with expiring waivers.
