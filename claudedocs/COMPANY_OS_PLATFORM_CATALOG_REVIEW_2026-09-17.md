# Review of the Company OS capability catalog — items 1–495

> **Archival evidence.** This review describes the 2026-09-17 dirty worktree and cited commit state, not the current product or release status. Regenerate it before using it for a live decision.

**Date:** 2026-09-17
**Tree:** `/Users/cno/hyper-stigmergic-morphogenesisII`, branch `fix/company-os-fixture-isolation`, HEAD `b311988d`, dirty
**Companion:** `claudedocs/COMPANY_OS_PRODUCT_AND_DEVICE_PLANE_REVIEW_2026-09-17.md` (product description, code map, items 496–555)
**Mode:** read-only. I checked the three cited sources, then grep-verified ~60 of the most falsifiable items against `src/`, `crates/`, `migrations/`, `scripts/`, and `web/company-console/`. No tests were run for this pass; where I cite test state it comes from yesterday's gate run or from the companion report.

---

## 0. Verdict

1. **On existence, the catalog is mostly right.** Every one of the 25 native-tool items (226–250) maps to a registered `company_*` tool name. All 19 optional lanes (462–480) have code in the tree. The 15 named gaps (481–495) are honest. The eight dynamic-workflow patterns, the delegation grant mechanics (redelegable / expiry / cascade / depth / re-parent), squads, the email operator queue, BaseLayer, Docker-default sandboxing, degraded startup, and telemetry consent all check out.
2. **On status, "Live" is carrying a meaning the reader will not hear.** The system map defines Live as "product path exists and should be treated as supported *in this repo*". The catalog inherits that word but drops the definition. Against the release ledger the same tree scores **0 of 17 release-supported, `releaseGate: "blocked"`, 6/20 on the market-readiness gate**, with the Rust test suite unexecuted since the last governance fixes. Every "Live" in this list means *present and treated as supported by developers*, not *evidenced for a release candidate*. That sentence has to travel with the catalog.
3. **The count is wrong on its face and right underneath.** The header says 250; the list has 495 numbered lines. Collapsing obvious enumerations (nine "company-scoped X" lines, ten fields of one ops-overview endpoint, six work-mode names plus six "per work mode" lines, eight pattern names, six connector-session context fields, five agent-mail verbs, …) lands in the **250–280 range** (§1, C1). The 495 lines are sub-items; the 250 is the honest product-level figure. Say which one you mean.
4. **Fourteen items are mislabelled** (§3): thirteen are "Live" for things that are a string label, prompt text, a feature that is compiled out by default, or a view mode that does not exist; one gap (485) has been closed in uncommitted work. None of these change the shape of the product; all of them would embarrass a demo.
5. **The practical summary at the bottom of the catalog is accurate** — `operator intent → task/run → bounded context → native worker → governed tool use → evidence/artifact → grade/approval → durable promotion` is the loop the code implements, the docs claim, and the ledger rows (419k governance events, 125k memory receipts, 1,725 successful runs) reflect. The catalog's problem is granularity and the word "Live", not the story.

---

## 1. Catalog-level findings

### C1 — Header says 250, list says 495: enumeration inflation

The numbered list counts sub-items as capabilities. The clearest cases:

| Lines | What they enumerate | Product-level count |
|---|---|---|
| 6–14 | "Multi-company isolation" then eight "Company-scoped X" | 1 |
| 51–53, 226–228 | create / list / update tasks (API), then again as tools | 2 |
| 57–63 | state event history, replay, drift check; title history; metadata history, replay | 2 (event-sourced task state + history replay) |
| 128–133 | six scope names | 1 (principal scopes) |
| 151–158 | shared / private / broadcast / scoped / source-tagged memory; search / append / list | 2 |
| 211–223 | six work-mode names + six "per work mode" attributes | 1 (and see C3) |
| 234–238 | five `company_agent_mail_*` verbs | 1 |
| 253–257 | five artifact kinds | 1 |
| 271–276 | session uploads dir, artifacts dir, metadata; create / read / close | 1 |
| 292–297 | six fields of the connector-session context | 1 |
| 298–305 | four trigger types + filters + logs + events + task creation | 2 |
| 331–340 | ten fields returned by one endpoint (330, ops overview) | 0 (already item 330) |
| 341–346 | six "recovery context" phrasings of the same endpoint | 1 |
| 421–428 | eight `dynamic_workflow` pattern names | 1 |
| 441–448 | eight attributes of the Markdown agent contract | 2 |
| 453–461 | nine sub-checks of `agent-red-squigglies` + generated-command architecture | 2 |

Applying collapses of this kind across the list removes roughly 200–240 lines; the remainder is 250–280 product-level capabilities, consistent with the catalog's own headline. Either number is defensible — but a reader who hears "495 live capabilities" is being told something the tree does not say.

### C2 — "Live" ≠ released; the caveat is missing

The three sources all carry the caveat the catalog drops:

- System map: *"Live — product path exists and should be treated as supported in this repo."*
- `COMPLETE_COMPANY_OS.md` Known Gaps: *"Untracked Company OS surface … Product truth should become committed truth."*
- `supported-capabilities.json` (`asOf: 2026-09-16`): `releaseGate: "blocked"`, 13 `must-prove`, 2 `preview`, 2 `developer-only`, **0 `release-supported`**.

And from yesterday's gate: market-readiness 6/20; 0/9 maturity evidence; eval release matrix and Velora results never produced; Console lint, dependency-boundary, and mutation-auth regressions from uncommitted work; Rust suite unexecuted (24 GiB link floor vs 16 GiB free).

The catalog should open with one line: *Live = present in the repo and treated as supported by its developers; nothing in this list is yet evidenced for a release candidate.*

### C3 — Labels and prompt text presented as mechanisms (211–224)

Work modes exist as **a string**: a `work_mode` field the worker writes into `turn_plan`, an agent-definition field, a `governed_prompt` slot, an OTel attribute (`hsm.route.work_mode`), and an enum parameter on `company_retrieval_program_run` (`src/tools/company_os_tools.rs:5080`). Grep for any per-mode context budget, tool-call budget, evidence budget, artifact schema, cheap grader, or promotion gate keyed on that string finds nothing in `http_worker.rs` or the tools. Items **211–217 are Live as a routing label; 218–223 are not backed.**

Item **224** "Supervisor orchestration across structured, unstructured, and analytic lanes" is a paragraph of the worker's system prompt (`src/company_os/http_worker.rs:3349–3351`: *"Worker lanes (structured + unstructured + analytics) — same run; right tools per lane"*). That is guidance to the model, not an orchestrator.

### C4 — Feature-gated code listed under Live core (112–113)

`sync_paperclip_goals_post` and `mod paperclip_sync` are behind `#[cfg(feature = "paperclip-experiments")]` (`src/company_os/http_goals.rs:33,71,79`, `src/company_os/mod.rs:242`). The spine doc says the feature is **off by default and `hsm_console` never composes it**; the feature sits in the `legacy-binaries` group. Items 112–113 belong under §"optional / experimental" (462–480), not under "Goals, projects, organization — Live".

### C5 — Items the sources themselves call incomplete

- **263 "Split diff view"** — `WorkspaceDiffReviewPanel.tsx` has `reviewMode: "overview" | "focused" | "reading" | "full"`; no side-by-side mode. The `split*` identifiers in `workspace-diff-review-model.ts` split a patch string into files. 261 (dedicated review) and 262 (unified) are real; 263 is not.
- **48 "Command-K / unified-search handoff"** — `app/lib/company-search.ts` + `components/ui/command.tsx` exist, so "Live / Partial" is fair; note `COMPLETE_COMPANY_OS.md` still lists "unified search" under Paperclip-parity gaps, so the doc is stale, not the catalog.
- **36 "Trust-trail interface"** — it is a search alias (`route-trust → /workspace/trace`), i.e. the trace page under another name. Fine as a label; it is not a separate surface.

### C6 — Stale against the working tree

- **485 "Strong protected-assignment permissions" (listed as a gap)** — at HEAD the system map says Gap. In the working tree the same row says **Live**: `company_os:assignments` is a distinct authority in `http_tasks.rs` and `work_package_governance.rs`, with one untracked `sqlx::test` (`assignment_authority_tests.rs`, unexecuted). The catalog reflects HEAD; the tree has moved. Label: *Live-uncommitted, test unexecuted.*
- **371 "Budget enforcement at checkout" (Live)** — true for the worker path. The GTM review found Console chat reaching `/runtime/v1/chat/completions` outside `enter_company_llm_scope`, so spend ceilings and the kill switch did not cover that path; a 5-line fix sits uncommitted in `src/llm/client.rs` with its test unexecuted. Label: *Live, with a known bypass fixed in uncommitted work.*

### C7 — The sources do not contain this list

None of the three cited documents contains the number 250, a numbered list, or most of the item wording. The catalog is a synthesis (a good one) — it should say so and name its author/date, because its granularity decisions (C1) and status words (C2) are editorial, not sourced.

---

## 2. Spot-check table

Verdict legend as in the companion report. "Live-label" = the name exists as a string/route/alias but the described mechanism does not.

| # | Item | Catalog says | Verdict | Evidence |
|---|---|---|---|---|
| 2 | One-command startup | Live | **Live** | `scripts/company-os-up.sh`; public Docker path 200 today |
| 16 | Degraded UI/API-only startup | Live | **Live** | `company-os-up.sh:970–991`, `HSM_COMPANY_OS_ALLOW_DEGRADED=1` |
| 18 | Default OpenRouter lane | Live | **Live** | `HSM_AGENT_CHAT_PROVIDER` default `openrouter` (`company-os-up.sh:19`) |
| 19 | Explicit Ollama lane | Live | **Live** | `ollama\|vllm\|openrouter` accepted (`company-os-up.sh:180`); the root-crate `ollama-provider` feature is the *legacy* provider and is irrelevant to this lane |
| 20 | Docker tool sandbox default | Live | **Live** | `docker_bash_enabled()` → `true` unless `HSM_DOCKER_BASH=0`/`HSM_UNSAFE_HOST_BASH`; default `--network none` (`src/harness/docker_bash.rs:39–62`) |
| 36 | Trust-trail interface | Live | **Live-label** | search alias to `/workspace/trace` (`company-search.ts:43`) |
| 48 | Command-K / unified search | Live/Partial | **Partial** | `company-search.ts`, `ui/command.tsx` |
| 50 | Power Mode | Live/Partial | **Live** | `PowerModeContext.tsx`, used in `workspace/layout.tsx`, `settings`, `promotion` |
| 102–109 | Delegation bounded by hierarchy, redelegable, expiry, cascade, depth, re-parent | Live | **Live** | 1 / 42 / 3 / 5 / 4 files respectively in `src/company_os` |
| 112–113 | Paperclip goal/DRI sync | Live | **Optional, compiled out** | C4 |
| 114–115 | Squads, memberships | Live | **Live** | `migrations/20260701120000__paperclip_parity_runtime.sql`, 3 source files |
| 121–126 | `requires_human`, inbox, governance ledger, escalation, repair state, verifier hooks | Live | **Live** | `governance_events` 419,148 rows; `company_task_requires_human` tool; 126 says "concept and hooks" — honest |
| 141 | Governance admission checks | Live | **Live** | mutation-auth inventory 462/411/316/69 (CI gate) |
| 173–177 | Skills from repo, external dirs, catalog, progressive disclosure | Live | **Live** | `HSM_SKILL_EXTERNAL_DIRS`; `./skills` prepended at startup |
| 186–191 | Agent chat ×6 | Live | **Live** (1–2 capabilities) | `agent-chat-e2e.test.mjs` live suite; NDJSON stream |
| 194 | Native ReAct worker | Live | **Live** | `http_worker.rs` (9,198 lines); 1,725 successful runs |
| 208 | Chat safety policy | Live | **Live** | strict chat safety forced in the Compose contract (`SECURED_LOCAL_DEPLOYMENT.md`) |
| 211–217 | Work-mode routing + six modes | Live | **Live-label** | C3 |
| 218–223 | Budgets / schemas / graders / gates *per work mode* | Live | **Not backed** | C3 — no per-mode code path |
| 224 | Supervisor orchestration across lanes | Live | **Prompt text** | `http_worker.rs:3349–3351` |
| 226–250 | 25 native tools | Live | **Live 25/25** | registry names: `company_create_task … company_tool_call` (72 distinct `company_*` names across the tool sources, 64 of them classified in `src/tools/mod.rs`) |
| 261 | Dedicated workspace diff review | Live | **Live** | `WorkspaceDiffReviewPanel.tsx`, `/workspace/review` |
| 262 | Unified diff view | Live | **Live** | `isCompleteUnifiedPatch`, patch rendering |
| 263 | Split diff view | Live | **Absent** | C5 |
| 264 | Governed review annotations | Live | **Live** | panel + `http_ops.rs`, `http_companies.rs` |
| 313–314 | BaseLayer template + session lifecycle | Live/Partial | **Live, provider-backed** | `connectors.rs`, `runtime_console.rs`; truth table: "Yes with provider running" |
| 315–317 | Email HITL operator queue, reply proposals/decisions | Live/Partial | **Live** | `migrations/20260413223000__company_email_operator_queue.sql`; `company-mailops` MCP |
| 318 | Partial OAuth lifecycle | Live/Partial | **Partial** (as stated) | connector-account OAuth history slice |
| 330–340 | Ops overview + ten fields | Live | **Live** (1 capability) | C1 |
| 347–351 | Run ledger, event ledger, typed schema, list/append APIs | Live | **Live** | `agent_runs`, run-execution events |
| 352 | Trace store | Live | **Live (ledger); projection dormant** | Postgres is the store; OTel→OpenSearch verified once in a colima VM (273 traces), not running today |
| 353 | Trace-router lab surface | Live | **Lab** | system map files it under Lab routes |
| 365 | Runtime optional-lane badges | Live | **Live** | `runtime_console.rs:58,169` |
| 371 | Budget enforcement at checkout | Live | **Live, known bypass** | C6 |
| 372–374 | Telemetry consent / opt-in / self-hosting control | Live | **Live** | `src/telemetry.rs` off by default; `hsm.telemetry.v1`; `install.sh --telemetry` |
| 375 | Health/readiness | Live | **Live; metrics not** | `/metrics` + `HealthChecker` mounted; LLM counters never increment, `send_alert` has no caller (B-12) |
| 376–382 | Cheap grading, eval packs, declarations, bindings, KPIs, thresholds | Live | **Live** (2–3 capabilities) | `artifact_grade`, `promotion_gate` persisted in runs (new-operator proof) |
| 389–399 | Runtime-policy candidates → promote/rollback → provenance | Live | **Live, human-gated** | SI loop: 712 failures, 163 proposals, 155 replay-failed, 6 applied |
| 400–401 | LongMemEval, YC-Bench lanes | Live/Lab | **Present** | 28 / 11 files |
| 402 | HSM-native SMB eval lane | Live/Lab | **Present** | `src/eval/hsm_native_metrics.rs`, `scripts/run_hsm_native.sh` |
| 405 | Claude/Ax harness lane | Live/Lab | **Present, optional** | `execution_controller.rs`, `docs/company-os/ax-harness-evolution-stack.md` |
| 406 | `smol_code` lane | Live/Lab | **Eval-only** | truth table says "Eval-only" |
| 407–415 | Snapshots ×9 | Live/Lab | **Live** (2 capabilities) | C1 |
| 418–433 | Dynamic workflows, 8 patterns, budgets/DRI/stop/artifacts/outcomes | Live/Lab | **Live** (2–3 capabilities) | `company_dynamic_workflow_run`; all 8 pattern strings in one source file |
| 434–435 | GEPA boundary, asupersync | Lab | **Present** | 42 / 35 files; asupersync pinned 0.3.9 |
| 436–438 | OpenAPI, TS SDK, Python SDK | Live | **Live** | `company-os-sdk/{openapi/company-os.openapi.yaml,typescript,python}` |
| 449–451 | MCP server, stdio, approval confirmations | Live | **Live in-tree; npm unpublished** | `services/company-os-mcp-server` 147/147; `confirm=true` server-verified (AG-5) |
| 456–461 | Red-squigglies + 5 warning kinds | Live | **Live** (1–2 capabilities) | `scripts/agent-red-squigglies.sh` PASS today |
| 462–480 | 19 optional lanes | Optional | **All present** | RLM 48 files, OpenCode 15, Harbor 8, SGLang 14, GraphJin 6, Graphify 7, Codegraph 9, PyO3 8, BaseLayer 12, Ralph 38, browser-lab 10, runtime mesh 8 |
| 481–495 | 15 named gaps | Gap | **Honest** — except 485 (C6) | |

Not spot-checked (taken from the system map's Live rows without independent grep): 21–35, 37–47 console pages (81 pages exist; names match the map's route list), 54–90 task fields, 91–101, 116–120, 127–150, 159–172, 178–185, 192–210, 251–260, 265–312, 319–329, 354–370, 383–388. Nothing in those ranges contradicts what I saw while reading `http_tasks.rs`, `http_ops.rs`, and the migrations for the companion report, but I did not verify them line by line.

---

## 3. Corrected labels — the minimal edit list

| # | From | To | Why |
|---|---|---|---|
| header | "250 product-level capabilities" over a 495-line list | state both: ~250–280 capabilities, 495 sub-items | C1 |
| preamble | (none) | "Live = present and supported in-repo; 0/17 release-supported as of 2026-09-16" | C2 |
| 36 | Live interface | Live (alias of the trace page) | C5 |
| 112–113 | Live | Optional / experimental (compiled out by default) | C4 |
| 211–217 | Live | Live as a routing label | C3 |
| 218–223 | Live | Not implemented — remove or move to gaps | C3 |
| 224 | Live | Prompt guidance, not orchestration | C3 |
| 263 | Live | Absent — remove | C5 |
| 352 | Live | Live (Postgres); OpenSearch projection verified once, dormant | §2 |
| 353 | Live | Lab | §2 |
| 371 | Live | Live; Console-chat bypass fixed in uncommitted work, test unexecuted | C6 |
| 375 | Live | Live for health; metrics/alerting unmeasured (B-12) | §2 |
| 406 | Live/Lab | Eval-only (truth table) | §2 |
| 485 | Gap | Live-uncommitted; `company_os:assignments`, 1 sqlx test unexecuted | C6 |

Everything else can keep its label under the C2 preamble.

---

## 4. What I did not verify

No tests were executed for this pass. I did not open the running Console (API on `:3847` was down yesterday and not started today), did not run the market-readiness gate again, and did not read the ~330 items I list above as "not spot-checked" beyond confirming that the console pages and migrations they refer to exist. Row counts and gate results are from 2026-09-16.

## 5. How to keep this catalog true

The repo already has the right artifact: `docs/company-os/supported-capabilities.json` — capability id, surface, status with a defined vocabulary (`release-supported / must-prove / preview / developer-only`), and an `evidence[]` array that the release gate reads. The 495-line list is the same information hand-written without evidence pointers, which is why "Live" drifted. The durable fix is to grow that JSON (it has 17 entries; it needs the ~250 product-level ones) and **generate** the human-readable catalog from it, so a status can only change when its evidence does. Until then, treat this catalog as a well-made inventory of what exists, and the JSON as the only source for what is supported.
