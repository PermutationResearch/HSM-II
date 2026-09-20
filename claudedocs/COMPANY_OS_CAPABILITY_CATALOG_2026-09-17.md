# Company OS capability catalog — corrected, 2026-09-17

> **Archival evidence.** This report describes the 2026-09-17 dirty worktree and cited commit state, not the current product or release status. Regenerate it before using it for a live decision.

**What this is.** A numbered inventory of Company OS product surfaces: **840 entries** — 495 for the original platform inventory (items 1–495), 60 for the separate planned employee-device scaffold (496–555), 10 for governed RTK output projection (556–565), 135 for the actual Zeron-based Company OS Desktop (566–700, including five explicit native gaps), and 140 bottom-up-discovered Console, tool, API, MCP/CLI, skill, and operator surfaces (701–840). Entries are sub-items, not capabilities: collapsing aliases, fields, transport variants, and related verbs gives roughly **450 product-level capabilities**. When you quote a number, quote **840 entries** (what is listed) or **~450 capabilities** (what they describe) — not both as the same thing.

**What "Live" means here.** Exactly what the system map means: *the product path exists in this repository and its developers treat it as supported.* It does **not** mean release-evidenced. As of 2026-09-16 the release ledger (`docs/company-os/supported-capabilities.json`) has **0 of 17 capabilities release-supported**, `releaseGate: "blocked"`, 13 `must-prove`; the market-readiness gate scored 6/20; the Rust test suite has not executed since the last governance fixes (24 GiB link floor vs 16 GiB free). Nothing in this document is a release claim.

**Status vocabulary.**

| Status | Meaning |
|---|---|
| **Live** | Product path exists in the repo; treated as supported by its developers. Not release-evidenced. |
| **Partial** | Core pieces exist; the surface is not complete or polished end to end. |
| **Lab** | Advanced lane, not the beginner product path. |
| **Optional** | Extension; not required for the core loop; may be feature-gated or provider-backed. |
| **Label** | The name exists (route alias, string field, prompt text); the mechanism the name implies does not. |
| **Uncommitted** | Implemented in the working tree, not at HEAD; tests written but unexecuted. |
| **Withdrawn** | No evidence in the tree; the entry is kept for numbering and marked as not claimed. |
| **Gap** | Named missing feature, not claimed. |
| **Planned** | Device plane (496–555): design plus an untracked Phase-0 scaffold; not shipped, not installable. |
| **Desktop working tree** | Implemented in the Zeron fork's current working tree. This is implementation evidence, not a signed/notarized or release-supported claim. |

**Sources.** Synthesized from `docs/company-os/TASK_OS_SYSTEM_MAP.md` (status labels), `docs/company-os/COMPLETE_COMPANY_OS.md` (component truth table), `docs/company-os/world-model-and-intelligence.md`, `docs/company-os/RTK_OUTPUT_PROJECTION.md`, `external/company-os-desktop/COMPANY_OS_FORK.md`, `external/company-os-desktop/docs/runtime-capability-matrix.md`, `external/company-os-desktop/docs/PARITY.md`, and the native desktop source under `external/company-os-desktop/crates/{ui,engine,harness}`. The bottom-up pass additionally inventories `web/company-console/app/workspace`, `src/tools::register_all_tools`, `src/company_os`, the Cargo workspace, `services/company-os-{mcp,desktop-mcp}-server`, `skills`, and `scripts/company-os*`. The two earlier evidence reviews remain authoritative for their original ranges: `claudedocs/COMPANY_OS_PLATFORM_CATALOG_REVIEW_2026-09-17.md` (items 1–495) and `claudedocs/COMPANY_OS_PRODUCT_AND_DEVICE_PLANE_REVIEW_2026-09-17.md` (items 496–555). The item wording is editorial; the evidence pointers are not. Parent tree: branch `fix/company-os-fixture-isolation`, HEAD `b311988d`, dirty. Desktop fork: HEAD `237597c`, dirty; additions labeled **Desktop working tree** are not release claims.

**The loop this catalog describes.** `operator intent → task/run → bounded context → native worker → governed tool use → evidence/artifact → grade/approval → durable promotion`. That loop is implemented, documented, and reflected in the ledger (419,148 governance events, 125,223 memory-admission receipts, 1,725 successful runs across 139 companies as of 2026-09-16).

---

## Changes from the previous catalog

| Where | Was | Now | Why |
|---|---|---|---|
| header | "250 product-level capabilities" over 495 lines | 555 entries ≈ 250 capabilities, both stated | entries are sub-items |
| preamble | none | Live definition + release status | the word was carrying an unheard meaning |
| 36 | Live interface | Live — **Label** (alias of the trace page) | `company-search.ts:43` → `/workspace/trace` |
| 112–113 | Live (core) | **Optional** — compiled out by default | `#[cfg(feature = "paperclip-experiments")]`; `hsm_console` never composes it |
| 211–217 | Live | Live as a **routing label** | `work_mode` is a string in `turn_plan`, a prompt slot, a retrieval-tool parameter |
| 218–223 | Live | **Withdrawn** | no per-work-mode budget/schema/grader/gate code path exists |
| 224 | Live | **Label** — prompt guidance | `http_worker.rs:3349–3351` is system-prompt text |
| 263 | Live | **Withdrawn** | review panel modes are overview/focused/reading/full; no split pane |
| 352 | Live | Live (Postgres); OpenSearch projection **dormant** | verified once in a colima VM; not running |
| 353 | Live | **Lab** | system map files it under lab routes |
| 371 | Live | Live; Console-chat bypass fix **Uncommitted** | 5-line fix in `src/llm/client.rs`, test unexecuted |
| 375 | Live | Live for health; metrics/alerting **unmeasured** | LLM counters never increment; `send_alert` has no caller (B-12) |
| 406 | Live/Lab | **Eval-only** | component truth table |
| 485 | Gap | **Uncommitted** | `company_os:assignments` in `http_tasks.rs` / `work_package_governance.rs`; 1 sqlx test unexecuted |
| 496–555 | (separate list) | **Planned**, folded in with per-item verdicts | Phase-0 scaffold, untracked; after the 2026-09-17 fixes, 2 of 5 legs of the employee loop hold (attach, offline) |
| 504, 526, 527, 533, 534, 552 | earlier verdicts | updated | 2026-09-17 fixes: pty sessions, policy-owned gateway, hostname, non-fatal enroll — see `COMPANY_OS_FIX_LEDGER_2026-09-17.md` |
| 556–565 | absent | **Live / Optional** RTK runtime projection | RTK is a governed product capability, even though the implementation is third-party software |
| 566–695 | absent | **Desktop working tree** | actual Zeron customer-shell inventory, distinct from the planned device scaffold and abandoned GPUiX port |
| 696, 697, 699 | absent | **Gap** | remaining native product gaps are stated instead of being implied complete |
| 698, 700 | committed | Live | native desktop implementation committed in Zeron (`56fbd90`) and its ledger projection (`9de09763`) |
| 701–840 | absent | **Bottom-up inventory** | Console routes, registered tools, API families, MCP/CLI surfaces, and operator assets that the top-down source set did not name |

Everything else keeps its label under the preamble above.

---

## Core platform — Live

1. Local-first Company OS deployment
2. One-command startup
3. Company Console operator UI
4. `hsm_console` API/runtime
5. Postgres canonical ledger
6. Multi-company isolation
7. Company-scoped APIs
8. Company-scoped workspace
9. Company-scoped memory
10. Company-scoped governance
11. Company-scoped spend ledger
12. Company-scoped connector ledger
13. Company-scoped task graph
14. Company-scoped agent roster
15. Local health endpoint
16. Degraded UI/API-only startup mode
17. Default native worker runtime
18. Default OpenRouter provider lane
19. Explicit local/Ollama model lane
20. Docker-based tool sandbox default

## Onboarding and operator console — Live / Partial

21. First-run workspace entry point
22. Create-company onboarding
23. Model-lane selection
24. Proof-demo workflow
25. Success checklist
26. Trust-summary onboarding
27. Dashboard
28. Task workspace
29. Approvals inbox
30. Agent roster interface
31. Results and quality interface
32. Agent hiring interface
33. Model management interface
34. Cost interface
35. "My work" interface
36. Trust-trail interface — **Label**: a unified-search alias for the trace page (`/workspace/trace`), not a separate surface
37. Automation interface
38. Guardrails interface
39. Workflow interface
40. Council interface
41. Playbooks interface
42. Packs/marketplace interface
43. Connectors interface
44. Activity/intelligence interface
45. Map/graph interface
46. System-health interface
47. Settings interface
48. Command-K / unified-search handoff — Partial
49. Runtime-status badges
50. Power Mode advanced-surface visibility

## Task management and operational work — Live

51. Create tasks
52. List tasks
53. Update tasks
54. Delete/tombstone task history
55. Task specifications
56. Task status transitions
57. Task state event history
58. Task state replay
59. Task state projection-drift checks
60. Optimistic version fences
61. Task title history
62. Task metadata history
63. Task metadata replay
64. Task ownership
65. Task DRI assignment
66. Task priority
67. Task SLA configuration
68. Task escalation state
69. Task human-gate state
70. Task status reasons
71. Task context notes
72. Task attachments
73. Task workspace attachments
74. Task dependency edges
75. Task checkout leases
76. Task release
77. Task handoffs
78. Follow-up task creation
79. Spawned subtasks
80. Parent/fork lineage
81. Task display numbers
82. Declarative task step policies
83. Task capability references
84. Task `llm-context` rehydration
85. Task audit trail
86. Task failure and repair visibility
87. Task run snapshots
88. Task comments / governed comments
89. Task-level spend links
90. Task-ledger import/export

## Goals, projects, organization, and accountability — Live

91. First-class goals
92. Goal/project links
93. Goal ancestry
94. Goal replay history
95. Project records
96. Company-agent records
97. Agent personas
98. Agent profiles
99. Agent role budgets
100. Agent reporting lines
101. Org-chart management
102. Delegation bounded by reporting hierarchy
103. Self-assignment restrictions
104. Downward assignment restrictions
105. Redelegable grants
106. Delegation expiry
107. Delegation revocation cascades
108. Delegation depth limits
109. Re-parenting invalidation of grants
110. First-class DRI assignments
111. Manual DRI CRUD
112. Paperclip-goal synchronization — **Optional**: compiled only with the `paperclip-experiments` feature (off by default; never composed into `hsm_console`). Listed again under §Optional lanes.
113. Paperclip-DRI synchronization — **Optional**: same gate as 112
114. Squads
115. Squad memberships
116. Company context markdown
117. Workforce context in model prompts
118. Persona-to-agent resolution
119. Agent-run profile resolution
120. Org information in operations overview

## Governance, approvals, and policy — Live

121. `requires_human` task escalation
122. Human approval inbox
123. Governance-event ledger
124. Escalation records
125. Human-visible repair state
126. Separate-verifier concept and hooks
127. Approval-sensitive tool boundaries
128. Principal scopes
129. Task-mutation scopes
130. Memory-mutation scopes
131. Connector-mutation scopes
132. Scenario-mutation scopes
133. Validation-mutation scopes
134. Tool principal binding
135. Tool scope binding
136. Tool-cycle checkpoints
137. Mutation receipts
138. Idempotency metadata
139. Causation metadata
140. Correlation metadata
141. Governance admission checks
142. Policy-prompt drafts
143. Runtime-policy deltas
144. Context-policy history
145. HITL preference history
146. Administrative replay repair
147. Administrative checkpoints
148. External stream-head anchoring
149. Credential-safe event history
150. Global-platform authority as an explicit opt-in

## Memory, knowledge, retrieval, and skills — Live

151. Shared company memory
152. Agent-private memory
153. Broadcast memory
154. Scoped memory writes
155. Source-tagged memory writes
156. Memory search
157. Memory append
158. Memory artifact listing
159. File ingestion into memory
160. Web ingestion into memory
161. Company memory API
162. Memory edges
163. Durable company facts
164. Evidence-bearing retrieval artifacts
165. Bounded retrieval programs
166. Memory-plus-workspace retrieval
167. Retrieval evidence persistence
168. Retrieval artifacts saved as shared memory
169. Workspace/document retrieval
170. Context-artifact retrieval
171. ColGREP-style code retrieval
172. Capability-aware task context
173. Skills loaded from the repository
174. External skill directories
175. Skill catalog discovery
176. Progressive skill disclosure
177. Skill read/list patterns
178. SOP/playbook references on tasks
179. Pack references on tasks
180. Tool references on tasks
181. Agent references on tasks
182. Memory/prompt-context manifests
183. Document headings/TOC in context
184. Institutional knowledge promotion ladder
185. Trace-to-skill promotion gates — Partial (verifier/human-gated)

## Agent chat and execution — Live

186. Operator agent chat
187. Streaming agent chat
188. NDJSON execution stream
189. Task-aware chat turns
190. Company-aware chat turns
191. Persona-aware chat turns
192. Worker-first execution routing
193. Chat-first routing where configured
194. Native ReAct worker
195. Tool-enabled worker turns
196. Run-record creation
197. Run terminal outcomes
198. Artifact-shaped final outputs
199. Evidence capture during execution
200. Tool start/completion events
201. State-transition events
202. Owner/DRI handoff events
203. Promotion-gate events
204. Worker telemetry waiting
205. Chat timeout controls
206. Agent-chat turn idempotency
207. Streaming shape controls
208. Chat safety policy
209. Conversation deletion
210. Run waiting status
211. Work-mode routing — **Live as a routing label**: `work_mode` is a string the worker writes into `turn_plan`, a governed-prompt slot, an OTel attribute, an agent-definition field, and a parameter of `company_retrieval_program_run`. It shapes the prompt and tags artifacts; it does not select a code path.
212. `research_brief` mode — label (see 211)
213. `repo_diagnosis` mode — label (see 211)
214. `decision_memo` mode — label (see 211)
215. `document_extract` mode — label (see 211)
216. `task_plan` mode — label (see 211)
217. `direct_answer` mode — label (see 211)
218. Context budgets per work mode — **Withdrawn**: no budget is keyed on `work_mode`
219. Tool-call budgets per work mode — **Withdrawn**: no budget is keyed on `work_mode`
220. Evidence budgets per work mode — **Withdrawn**: no budget is keyed on `work_mode`
221. Artifact schemas per work mode — **Withdrawn**: artifact schemas are not keyed on `work_mode`
222. Cheap graders per work mode — **Withdrawn**: `artifact_grade` is not keyed on `work_mode`
223. Promotion gates per work mode — **Withdrawn**: `promotion_gate` is not keyed on `work_mode`
224. Supervisor orchestration across structured, unstructured, and analytic lanes — **Label**: a paragraph of the worker system prompt (`http_worker.rs:3349–3351`) instructing the model to organize its own plan into lanes; there is no orchestrator component
225. Confidence/gap/HITL reflection guidance

## Native Company OS tools — Live

All 25 map to registered `company_*` tool names (72 distinct names exist across the tool sources; 64 are classified in `src/tools/mod.rs`).

226. Create task tool — `company_create_task`
227. List task tool — `company_list_tasks`
228. Update task tool — `company_update_task`
229. Human-required escalation tool — `company_task_requires_human`
230. Subagent-delegation tool — `company_delegate_subagent`
231. Run-feedback append tool — `company_run_feedback_append`
232. Feedback-to-task promotion tool — `company_promote_feedback_to_task`
233. Papercut reporting tool — `company_papercut`
234. Agent mail send tool — `company_agent_mail_send`
235. Agent mail acknowledge tool — `company_agent_mail_ack`
236. Agent mail inbox tool — `company_agent_mail_inbox`
237. Agent mail read tool — `company_agent_mail_read`
238. Agent mail overdue tool — `company_agent_mail_overdue`
239. Company web search tool — `company_web_search`
240. Company web-run tool — `company_web_run`
241. Wideband research tool — `company_wideband_search`
242. OCR extraction tool — `company_ocr_extract`
243. SQL-query tool — `company_sql_query`
244. Schema-search tool — `company_schema_search`
245. Schema-describe tool — `company_schema_describe`
246. Sandbox execution tool — `company_sandbox_exec`
247. Tool batch execution — `company_tools_batch`
248. Tool discovery — `company_tool_discover`
249. Tool description lookup — `company_tool_describe`
250. Tool invocation through catalog — `company_tool_call`

## Workspace, artifacts, and review — Live

251. Workspace file APIs
252. Workspace catalog APIs
253. Blob/artifact storage
254. Document artifacts
255. Context artifacts
256. Evidence artifacts
257. Workflow snapshot artifacts
258. Artifact grades
259. Artifact-grade persistence
260. Artifact review surfaces
261. Dedicated workspace diff review — `WorkspaceDiffReviewPanel`, `/workspace/review`
262. Unified diff view
263. Split diff view — **Withdrawn**: the panel's modes are overview / focused / reading / full; there is no side-by-side view
264. Governed review annotations
265. Review bundle budgets
266. Broker-authoritative review artifacts
267. Workspace task context
268. Workspace paths in `llm-context`
269. File provenance support
270. Isolated ephemeral workspace sessions
271. Session uploads directory
272. Session artifacts directory
273. Session metadata
274. Create workspace session
275. Read workspace session
276. Close workspace session without deleting it

## Connectors, integrations, and external action — Live / Partial

277. Connector catalog
278. Connector templates
279. Connector records
280. Connector-account records
281. Linked external accounts
282. Company-scoped connector credentials
283. Credential encryption/rewrap
284. Credential redaction
285. Connector health/error fields
286. Connector operation-run records
287. OpenAPI tool-source ingestion
288. MCP tool-source ingestion
289. Connector-account discovery
290. Account-aware connector ranking
291. Connector category filtering
292. Connector session records
293. Preferred connector session context
294. Allowed-toolkit session context
295. Connector thread context
296. Connector user-reference context
297. Connector-session status
298. Trigger subscriptions
299. Webhook triggers
300. Poll triggers
301. Schedule triggers
302. Manual triggers
303. Trigger filters
304. Trigger delivery logs
305. Trigger governance events
306. Trigger-driven task creation
307. "Deliver now" connector action
308. Executor bridge status
309. Executor connection handoff URLs
310. Executor connection synchronization
311. Executor MCP-session reuse
312. Provider-scoped connector sync
313. BaseLayer browser connector template — Live when the BaseLayer provider is running
314. BaseLayer browser-session lifecycle — Live when the BaseLayer provider is running
315. Human-in-the-loop email operator queue
316. Email reply proposals
317. Email reply decisions
318. Partial OAuth lifecycle handling — Partial

## Automation, routines, and recovery — Live / Partial

319. Automation worker tick
320. Trigger polling intervals
321. Scheduled task creation
322. Routine records
323. Routine-run records
324. Immutable routine replay history
325. Redacted routine-run history
326. Routine coalescing
327. Routine checkpoints
328. Routine repair records
329. Heartbeat state
330. Operations overview API
331. Task counts by status — field of 330
332. Goal counts — field of 330
333. Agent counts — field of 330
334. Spend summaries — field of 330
335. Budget summaries — field of 330
336. Recent-governance summary — field of 330
337. Ticket summaries — field of 330
338. Ticket synchronization status — field of 330
339. Organization summary — field of 330
340. Integration-status summary — field of 330
341. Task-trail recovery context
342. Failure-focused recovery context
343. Open-approval recovery context
344. Repair visibility
345. Context recovery after agent restart
346. Durable state over transient chat state

## Observability, trust, and spend — Live

347. Agent-run ledger
348. Run-execution event ledger
349. Typed action-event schema
350. Event listing API
351. Event append API
352. Trace store — Live as the Postgres run-event ledger; the OTel → OpenSearch projection was verified once (colima VM, 273 traces) and is **dormant** today
353. Trace-router lab surface — **Lab**
354. Tool usage records
355. Tool result spill storage
356. Run logs
357. Run summaries
358. Terminal-status reporting
359. Failure receipts
360. Mutation-reconciliation policy
361. Audit history
362. Trust trail
363. Trust verdicts
364. Trust summary
365. Runtime optional-lane badges
366. Cost surface
367. Spend ledger
368. Spend grouped by kind
369. Spend grouped by agent reference
370. Budget visibility
371. Budget enforcement at checkout — Live on the worker path. Console chat reached `/runtime/v1/chat/completions` outside `enter_company_llm_scope`, so ceilings and the kill switch did not cover it; the fix is **Uncommitted** (`src/llm/client.rs`, 5 lines, test unexecuted)
372. Telemetry consent
373. Telemetry opt-in/out
374. Self-hosting telemetry control
375. Health and readiness checks — Live for health; **metrics and alerting are unmeasured** (LLM counters never increment, `AlertManager::send_alert` has no caller, no request id crosses Console → Rust; B-12)

## Evaluation, quality, and promotion — Live / Lab

376. Cheap artifact grading
377. Evaluation packs
378. Per-company eval declarations
379. Persona bindings in eval packs
380. Scorer bindings in eval packs
381. KPI assertions
382. Promotion thresholds
383. Meta-harness smoke tests
384. Live agent-chat quality checks
385. Finalization scoring
386. Error scoring
387. Tool-use scoring
388. Response-length scoring
389. Runtime-policy candidate generation
390. Candidate-config artifacts
391. Evaluation deltas
392. Promotion experiments
393. Candidate-versus-baseline comparisons
394. Held-out snapshot evaluation
395. Promote decisions
396. Rollback decisions
397. Promotion provenance
398. Repeated-success promotion policy
399. Separate human/verifier promotion approval
400. LongMemEval integration lane — Lab
401. YC-Bench integration lane — Lab
402. HSM-native SMB evaluation lane — Lab
403. Rust meta-harness
404. Python meta-harness
405. Claude/Ax harness lane — Optional
406. `smol_code` evaluation lane — **Eval-only**

## Snapshots and dynamic workflows — Live / Lab

407. Native workflow snapshot capture
408. Snapshot listing
409. Snapshot retrieval
410. Snapshot hashes
411. Snapshot versions
412. Snapshot replay envelopes
413. Snapshot use in evaluation packs
414. Snapshot use in GEPA optimization — Lab
415. Snapshot use in operator review
416. Browser-snapshot capture tool
417. Configurable browser-snapshot shim
418. Native dynamic workflow planning
419. Dynamic workflow recording
420. Workflow-plan artifacts
421. `classify_and_act` pattern
422. `fan_out_and_synthesize` pattern
423. `adversarial_verification` pattern
424. `generate_and_filter` pattern
425. `tournament` pattern
426. `loop_until_done` pattern
427. `triage_quarantine` pattern
428. `lightweight_eval` pattern
429. Dynamic-workflow budgets
430. Dynamic-workflow DRI binding
431. Dynamic-workflow stop conditions
432. Dynamic-workflow artifact requirements
433. Dynamic-workflow terminal outcomes
434. GEPA optimizer API boundary — Lab
435. Structured-concurrency/asupersync experimental lane — Lab

## SDKs, standards, and interoperability — Live

436. OpenAPI specification — `company-os-sdk/openapi/company-os.openapi.yaml`
437. TypeScript SDK
438. Python SDK
439. Authenticated API client methods
440. Typed run-event clients
441. Markdown-agent parsing
442. Agent creation from Markdown definitions
443. YAML-frontmatter agent contracts
444. Agent tool declarations
445. Agent MCP declarations
446. Agent runtime declarations
447. Agent context-budget declarations
448. Ephemeral-workspace declarations
449. Dedicated Company OS MCP server — Live in-tree; npm package unpublished
450. Stdio MCP exposure
451. Approval-sensitive MCP confirmations
452. API contract ownership
453. Generated command architecture
454. Capability graph generation
455. Runtime inventory checks
456. Red-squigglies drift detection
457. Package-manager drift detection
458. Generated-file drift detection
459. Missing-test warnings
460. Beginner-UI lab-language warnings
461. MCP-overreach warnings

## Explicit optional / experimental execution lanes — Optional

Also optional, listed above for numbering: 112–113 Paperclip goal/DRI sync (feature-gated), 405 Claude/Ax harness, 313–314 BaseLayer (provider-backed).

462. RLM REPL executor
463. RLM tool-call bridge
464. Claude/Ax sidecar harness
465. OpenCode escalation
466. Harbor verifier lane
467. SGLang/Nemotron model lane
468. GraphJin intelligence lane
469. Graphify intelligence lane
470. Codegraph intelligence lane
471. Database-intelligence preview
472. PyO3/Python FFI bridge
473. Provider-backed browser snapshots
474. BaseLayer hosted browser infrastructure
475. Cloud-provider model lanes
476. Local Ollama model lane
477. OpenRouter cloud/free-model lane
478. Ralph refinement lane
479. Browser-harness lab lane
480. Runtime mesh visibility lane

## Important named gaps — not claimed as complete

481. Fully productized OAuth for every connector
482. Trigger actions beyond task creation
483. Slack/Discord notification connectors
484. Routine-scoped secret inheritance and revision history
485. Strong protected-assignment permissions — **Uncommitted**: `company_os:assignments` is a distinct authority in `http_tasks.rs` and `work_package_governance.rs` (owners/admins assign directly; delegated actors need the grant in addition to `company_os:tasks`; org-chart checks refuse upward/sideways assignment); one sqlx test in `assignment_authority_tests.rs`, unexecuted. Gap at HEAD.
486. Managed worktree reseed with conflict preview/recovery UX
487. Full Paperclip parity
488. Local-to-cloud upstream conflict-preview sync
489. Complete import/export UX polish
490. Mature reusable secret-binding picker
491. Fully polished connector/plugin configuration UX
492. Full routine UI/history experience
493. Broad routine action types
494. Learned, telemetry-ranked connector discovery
495. Turnkey unsupervised outbound-business autopilot

---

## Separate employee-device scaffold — Planned (not the Zeron desktop)

**Status of the whole section: Planned.** What exists is an untracked Phase-0 scaffold (`crates/companyos-device`, `packaging/companyos`, `native/companyos_desktop`, `docs/companyos-device`; ~3,900 lines; 15/15 crate tests, 2/2 Swift, 4/4 contract tests, all against fake shell-script harnesses). No release bundle, signing key, or download domain exists; no server route exists for any device endpoint. The employee loop — *install → enroll → attach a permitted harness → work offline → be governed through the ledger* — holds on two legs of five after the 2026-09-17 fixes (attach, offline/local); install, enroll, and ledger governance remain absent. The scaffold also introduces a third product identity (`companyos`, `com.companyos.*`) that conflicts with ADR 0004; see the device-plane review before treating any item below as a product surface.

Per-item verdicts (evidence in `COMPANY_OS_PRODUCT_AND_DEVICE_PLANE_REVIEW_2026-09-17.md` §3.2):

496. One-command employee-machine install (`install.sh` / `install.ps1`) — built, **not runnable** (no release, no pinned key, `get.companyos.app` does not resolve; `install.ps1` has no online mode)
497. Signed payload plus checksum verification before execution — built, unverified end-to-end
498. Idempotent installer — partial, untested
499. `companyos enroll --org / --token` — honest stub (exits 1, stores nothing)
500. Accountless local-first desktop mode after install — built, tested
501. Daemon auto-start on boot via systemd, launchd, or Windows service — partial (Windows is a scheduled task; only direct mode exercised)
502. Uninstall that preserves sessions, with explicit `--purge` — built, unverified
503. Air-gapped bundle install — built, unverified
504. Jamf, Intune, and fleet packaging — built, unverified (fixed 2026-09-17: the installer no longer aborts on the enroll stub; a release bundle and signing key are still required)
505. Linux `.deb`/`.rpm`, signed/notarized macOS DMG, and Windows MSI/MSIX — absent
506. `companyos://` protocol handler — built, unverified
507. Tray/menu state: “Managed by {Org}” — cosmetic (reads an env var)
508. `companyos` CLI — built, tested
509. `companyos-daemon` — built, tested
510. Live `start`, `stop`, `restart`, and `status` commands — built, tested (direct mode)
511. Shared-engine IPC for CLI and native UI — partial (file-drop IPC; the UI spawns the CLI per call)
512. `companyos status` against live health rather than fixtures — built, tested
513. `companyos doctor` — built, tested
514. `companyos doctor --fix` for real dependency repair — built, tested with a fake npm
515. Self-update and rollback subject to organization pinning — honest stub
516. Last-known-policy offline work — built, vacuous (nothing ever refreshes policy)
517. Native first-run window — built, not launched (single view, not a flow)
518. Native health chip for engine, policy, telemetry, and update state — partial (two of four chips are hard-wired green)
519. One-click repair action — built
520. Connect-harness gallery — partial (two hard-coded cards)
521. Spaces and attention-sorted sessions — absent
522. Live device-side diff/commit sidebar — absent
523. Desktop session pause, resume, and stop controls — built, tested with a fake harness
524. Future multi-device steering, with phone as peer and desktop as engine — absent
525. `HarnessAdapter` interface — partial (a static catalog struct; launch hard-coded to two adapters)
526. Launch, attach, and stream Claude Code — built, verified (fixed 2026-09-17): interactive sessions run under a pseudoterminal; real `claude` 2.1.220 alive at 8 s with the TUI rendering, clean stop; `harness input` delivers keystrokes. Limits: no `^C`/`SIGWINCH` (no controlling terminal); the native window shows the stream as text, not as a terminal
527. Launch, attach, and stream Codex — same pty runner; tested with a fake `codex`; the real binary was not probed
528. Adapter catalog: Cursor, Devin, Grok, Hermes, Pi, generic OpenAI, MCP, and custom HTTP — contract only ("catalogued but not executable")
529. Organization harness allow-lists and deny-lists — built, tested
530. Local harness detection plus install-or-instruct flow — built, tested
531. Harness event streaming without copying prompts or secrets into telemetry — vacuously true (no exporter)
532. OS keychain/platform secret storage for provider keys — macOS only
533. Company-gateway-only device model policy — built, tested (fixed 2026-09-17): a policy that requires the gateway must name `company_gateway_url`; the daemon sets the harness base URL to it and strips vendor keys from the child, verified against a shell that carried both
534. Device identity and credential rotation — partial: identity yes, hostname fixed 2026-09-17 (`gethostname`, placeholder repaired in place); credential rotation absent
535. Production enrollment against existing company-scoped APIs — absent
536. Policy sync from the governance ledger to devices — absent
537. Signed remote update, daemon restart, quarantine, and revoke commands — absent
538. Device inventory inside the existing Company Console — absent
539. Version pinning and percentage-rollout APIs surfaced in Console — absent
540. Device heartbeat: version, OS, policy hash, daemon state, and harness IDs — local state file only
541. Ledgered administrative and device actions using the canonical Postgres ledger — absent
542. Company isolation applied to devices as well as console tenants — absent
543. Disk-backed telemetry queue with allow-listed events — partial (validator only; no queue, no exporter)
544. Desktop telemetry redaction pipeline — partial (rejects, never called)
545. Telemetry levels: off, minimal, standard, diagnostics — contract only
546. In-app “What we send” view with 24-hour history — absent
547. Device telemetry deletion/DSR support — absent
548. Customer-managed telemetry sink — contract only
549. Local mode with outbound traffic off by default — built (crate has no HTTP client)
550. Desktop-exporter consent enforcement aligned with platform telemetry consent — absent (and a second telemetry schema)
551. Fresh Linux/macOS/Windows install acceptance test ending in a healthy daemon — not performed
552. Claude Code/Codex attach in two clicks or fewer when installed — partial (fixed 2026-09-17): two clicks now yield a live session; the window renders the stream as text, so a TUI needs a terminal view to be readable
553. Allow-list enforcement blocks disallowed harnesses — built, tested
554. Console device visibility within one heartbeat — absent
555. Control-plane outage does not prevent local coding work — built, vacuous (no control plane to lose)

---

## Governed runtime output projection — Live / Optional

These entries belong to the real Company OS execution plane, not to the planned
device scaffold. RTK is third-party software, but its governed integration is a
Company OS product capability and therefore belongs in the catalog.

556. Optional RTK 0.49.0 model-facing output projection for the governed `bash` tool
557. Original-command classification, admission, and receipt before any RTK rewrite
558. Strict quote-aware eligibility checks that reject compound commands, pipelines, redirections, substitutions, and multiline input
559. Rewrite validation requiring an accepted RTK exit code, a distinct command, an `rtk` executable prefix, and a second strict shell check
560. Existing sandbox, timeout, process-group cancellation, output bounds, checkpoints, and result spilling retained for projected execution
561. `HSM_RTK_MODE` control with `auto`, `disabled`, and `required` behavior
562. Raw-command fallback when RTK is unavailable or ineligible in `auto` mode
563. Private per-command RTK history database with estimated input, output, saved-token, savings-percent, and execution-time metadata
564. Content-addressed RTK recall while normal Company OS run evidence and result spilling remain authoritative
565. Checksum-pinned runtime and desktop RTK packaging, verified license inclusion, telemetry disabled, and no global agent-tool hooks

---

## Native Company OS Desktop (Zeron shell) — Desktop working tree

**Status of this section.** The Zeron-based GPUI application under
`external/company-os-desktop` is the sole customer desktop. GPUiX is abandoned
and is not a second product shell. The capabilities below are present in the
current desktop working tree; they are not claims that a signed/notarized public
release or the `customer_desktop_release` maturity gate has passed.

### Product identity, application shell, and navigation

566. Zeron-based Company OS Desktop as the sole customer-facing native shell
567. Explicit exclusion of the abandoned GPUiX renderer from releases and capability claims
568. Native Rust/GPUI renderer with the reusable engine, projections, RPC, updater, and packaging behind typed boundaries
569. Company OS authority for companies, principals, permissions, tasks, approvals, evidence, receipts, and terminal outcomes
570. Loro/CRDT desktop storage constrained to viewport and session continuity rather than business authority
571. `company-os-desktop` binary, `Company OS.app` bundle identity, and `~/.company-os-desktop` data home
572. Native gate, organization gate, boot splash, reconnect state, and application phases
573. WorkOS browser and headless authentication, refresh persistence, sign-out, organization listing, creation, and selection
574. Local/cache-first desktop startup without a dependency on Zeron's production tenant or edge
575. Canonical Company OS launcher startup/reuse with graceful ownership-aware shutdown
576. Engine, authentication, provider, Company OS, quota, and readiness state surfaced in native UI
577. Collapsible and drag-resizable left sidebar with persisted width
578. Drag-resizable right changes pane with persisted width and bounded layout
579. Native header variants, working/status strip, reconnect presentation, and non-shifting composer layout
580. Native navigation for conversations, devices, agents, shortcuts, appearance, notifications, archived sessions, and Company OS surfaces

### Native Company OS operator surfaces

581. Company home overview with work, goals, tasks, attention filtering, suggestions, and refresh
582. Native Company OS task-detail reading and task updates through typed RPC
583. Workforce roster with agent creation and refresh controls
584. Agent profile surface with instructions, skills, runtime information, and work history
585. Conversational agent builder with durable draft, preview, and governed apply flow
586. Chat-assisted agent adaptation with proposal-only changes before apply
587. Agent settings, save, removal, and explicit destructive-action confirmation
588. Agent capability and skill-library browsing
589. Agent recent-work and Company OS workflow reading
590. Native Company OS queue with task/run attention state
591. Connector accounts, connector catalog, setup details, health checks, and sign-in progress
592. MCP directory search, registry installation, source review, credential checks, server connection, tool discovery, permission review, blocking, and promotion
593. Lessons and recurring-override review surface
594. Beads/task-graph presentation surface
595. Native reporting and Company OS profile surfaces
596. Native trace explorer and conversational trace debugger
597. Company workspace files with read, write, search, and preview controls
598. Native account, login, readiness, model-quota, and provider-availability presentation
599. Native action, receipt, evidence, authorization, and proposed-diff cards projected from Company OS events

### Governed harness and provider execution

600. `company-os` as the default desktop harness and governed execution route
601. Harness, provider, model, reasoning, and advertised-model-option composition in the native picker
602. No selectable direct provider execution path in the customer desktop
603. Required Company OS provider broker for provider-backed desktop runs
604. Server-issued company, principal, scope, provider, and run grants validated before adapter launch
605. Broker-owned allowlisted provider credentials kept out of ACP frames, process arguments, transcripts, and viewport caches
606. Company OS run identity, policy, approvals, scoped tools, memory/context, evidence, and receipts around every governed provider turn
607. Exact harness and model identity recorded without inventing a nested ACP runtime
608. Governed subagent capability off by default and enabled only by an explicit signed run grant
609. Provider-native delegation redirected to a Company OS child task/run with its own scope and receipts
610. Governed standalone Codex adapter choice
611. Governed standalone Claude Code adapter choice
612. Governed Pi adapter and provider-qualified model choices
613. Governed Oh My Pi adapter and provider-qualified model choices
614. Cursor native ACP adapter with question, plan, todo, tool-call, and turn-boundary steering support
615. Grok ACP adapter with turn-boundary steering
616. Hermes ACP adapter with turn-boundary steering
617. Refusal of implicit nested runtimes and unbrokered production adapters
618. Short-lived Codex-subscription bridge into an isolated OMP agent store with cleanup on child exit
619. Per-turn isolated Pi home, agent directory, session, launch directory, MCP configuration, and selected-provider credential

### Conversation, queueing, continuity, and operator control

620. Per-chat Loro/CRDT documents as the native transcript and command continuity layer
621. Durable typed chat commands for run, steer, interrupt, and input response
622. Host-only command execution with processed-command idempotency and mark-before-execute semantics
623. TTL and supersession rules for stale, duplicate, or overtaken queued commands
624. Offline-tolerant remote delivery with durable nudges, reconnect replay, and cold-chat wakeup
625. Disk-backed run journal and crash recovery that marks interrupted work honestly
626. ACP model-silence correction: temporary event silence does not mark a live agent finished
627. Separate parked-session idle reaping so liveness correction does not create immortal sessions
628. Send, steer, stop, and governed cancel behavior in the shared composer
629. Shared pending-message queue visible while an agent is running
630. Editing of queued prompts before execution
631. Cancellation of queued prompts before execution
632. Reordering of pending prompts through typed RPC
633. Queued-message attachment references preserved through edit and reorder operations
634. Per-chat drafts and staged attachments retained across conversation navigation
635. Optimistic echo deduplication with prompt and attachment restoration after send failure
636. Compact-to-expanded composer morph without remounting the text input or losing the caret
637. Harness/model picker with harness locking after chat creation
638. Reasoning-level and model-option traits picker
639. Repository picker with search, folder browsing, add, clone, and create flows
640. Branch picker with isolated-worktree creation
641. Paged question panel with single-select, multi-select, typed answers, keyboard selection, and latched request state
642. Workspace-file mentions, Markdown mention projection, and debounced project search from the composer
643. Escape-to-cancel behavior outside active completion and preview overlays
644. Context-window usage gauge and warning states projected into the active session/composer
645. Token, latency, duration, and cost visibility in the trace/debugging surface

### Transcript, rich media, and streaming presentation

646. Virtualized native transcript sourced from the durable document projection
647. Markdown rendering with selectable text and syntax-highlighted code
648. Consecutive tool-call folding into expandable tool groups and typed tool chips
649. Company OS trace, tool, approval, evidence, receipt, and proposed-diff transcript components
650. Input-request and error chips with stable streaming layout
651. Streaming entry updates that preserve panel identity and reduce scroll jumps
652. Stick-to-bottom behavior with wheel-release, own-send re-engagement, and resize correction
653. Prompt message rail/minimap with active markers, hover previews, and click-to-scroll
654. Hover timestamps and responsive transcript gutters
655. Image and file attachment intake from picker, drag/drop, paste, and queued-message editing
656. Inline attachment thumbnails with owning-device readback and retry
657. Zoomable image lightbox for staged and transcript attachments
658. Chunked remote attachment upload with path-jailed reads and content references in prompts
659. Native macOS Appshots through the system capture picker
660. Appshots routed through the ordinary attachment preview, size-limit, remote-upload, durable-message, and failure-recovery path
661. Per-chat attachment caching and restoration without placing binary payloads in the business ledger

### Conversational trace debugging and live span observability

662. Native conversational trace debugger as a first-class Company OS desktop surface
663. Tenant-scoped PPL trace queries restricted to `otel-v1-apm-span-*`
664. Engine-side company, schema, source, identity-redaction, column, and row-bound validation before trace data reaches the renderer
665. Recorded run table with source, run, agent, status, duration, truncation, and observation state
666. Per-trace span-sequence drill-down with stable lifecycle ordering
667. True in-progress SSE streaming of active runs and tool/model span lifecycle events
668. Start/end span reconciliation without replacing the first observed start or inventing completion
669. Trace resource indicators for input/output/total tokens, context window, latency/duration, cost, errors, and tool success
670. Evidence-grounded AgentChat questions over selected trace and run context
671. Disk-backed trace-question outbox surviving desktop crashes between enqueue and obtain
672. Validated `[run:]`, `[trace:]`, and `[span:]` citations restricted to evidence supplied to the debugger
673. Durable AgentChat thread continuity for contextual follow-up questions
674. `why` investigations that combine trace rows, run story, and ordered run timeline
675. Explicit timeline investigations for selected runs
676. Workflow-frame comparison and diff investigations
677. Rewind, fork, and replay recovery previews that never claim an operation executed
678. Trace-to-run pivots into Company OS story, timeline, diff, preview, and recovery evidence

### Workspace, Git, terminal, desktop integration, and settings

679. Remote-safe workspace tree backed by the selected chat/device workspace host
680. Workspace filename search and debounced project navigation
681. Typed remote workspace reads and writes without assuming the renderer shares the host filesystem
682. Native file editor with save/error state
683. Syntax highlighting for source and diff content
684. Rendered Markdown workspace preview
685. Native image workspace preview
686. Repository add, clone, create, folder-listing, branch, and isolated-worktree operations
687. Checkout identity and device-side diff synchronization including untracked files, repair scans, bounds, hashes, and sidecars
688. Unified diff viewer with file/hunk/line rows, change counts, per-file collapse, and syntax coloring
689. Large-diff virtualization/time-sliced rendering and stable scrolling
690. Git History v2 with paginated commits, refs, current HEAD, and a topological branch graph
691. Commit selection into dedicated diff tabs with copyable commit identity
692. Native terminal tabs and splits with drag reorder, middle-click close, persisted layout, and session-scoped restoration
693. PTY input, resize, detach/reattach, bounded replay, sequence resume, exit state, and input coalescing
694. Native desktop notifications, notification-click conversation navigation, configurable sounds, and notification settings
695. Appearance, backgrounds, customizable shortcuts, composer preferences, and persisted desktop UI settings

### Explicit remaining native desktop gaps

696. Embedded native browser tabs, automatic local-app detection, stable preview URLs, and authenticated remote/P2P previews — **Gap**
697. ACP/provider-generated image artifact ingestion and inline rendering independent of ordinary user attachments — **Gap**
698. Separate terminal, source-code, and diff font-family preferences — **Live / committed**: Settings → Code fonts persists independent device-local choices, and the source/Markdown, PTY terminal, and Git-diff renderers each consume their own family (`56fbd90`).
699. Editable staged-review comments that can be revised before submission — **Gap**
700. Direct trace-to-commit correlation and navigation — **Live / committed**: immutable run-bound Git rewind evidence projects through the run story and opens the selected commit in Zeron’s existing commit-diff surface (`9de09763`, `56fbd90`).

---

## Bottom-up Console surfaces — Live / Partial / Label

The first catalog was generated from architecture documents and therefore
collapsed many actual pages into umbrella labels. These entries come from the
73 concrete `workspace/**/page.tsx` routes and their backing components. A page
is not automatically a live backend: mock-only and executor-missing pages are
marked honestly.

701. Architecture explorer backed by the versioned `/api/architecture` projection
702. Platform blueprints, five-layer view, data-flow view, dual-company architecture, entry points, and shared-abstraction presentation
703. Beads Kanban board with status columns and task detail
704. Beads graph camera plus JSON, statistics, DOT, and upstream-command coverage views
705. Context Canvas proof-to-work branch preview and governed branch creation
706. Company-scoped agent coordination channels and message streams
707. Advisory live agent presence with freshness and no authority implication
708. Agent-channel acknowledgement, moderation, immutable visibility ledger, and reasoned restore flow
709. DaemonPack validation, installation-readiness, wake-payload, workflow-pack, and agent-command workbench
710. Dead Star contributor registry and contributor-preservation workflow
711. Dead Star royalty ledger, pending/settled totals, and explicit royalty-event settlement
712. Revision-bound diagnostics inbox with producer, rule, severity, lifecycle, package, and task filters
713. Diagnostic code frames linked to source revision, run receipt, responsible task, command receipt, raw output, and separately labeled agent inference
714. Durable dialogue-branch inspection, rewind, and fork without mutating the canonical task/run ledger
715. Fleet telemetry summary with install inventory, last-seen state, and 24-hour activity
716. Mission Control admission view answering which work can start now and why
717. Parallel-safety evidence and admission-state explanation for ready, setup, running, human-gated, held, blocked, and reconciliation cases
718. Governed news-feed policy configuration
719. On-demand AI news digests with per-fetch/run receipts, source links, fallback state, noise classification, and follow-up candidates
720. Durable Slack/Discord notification subscription drafts — **Partial**: stored disabled because `send_notification` has no runtime executor
721. Operate directory joining authority, proof, runtime health, integrations, automation, and advanced operator surfaces
722. Capability Home with readiness projection and effective capability ledger
723. Global safe-mode viewing and governed update
724. Protected task-authority preview and effective delegation presentation
725. Agent Pixels operational floor with lanes, task ledger, receipts, approvals, and agent badges
726. Governed layered system-prompt editing, rationale, versioning, proposal history, and review
727. Outcome Radar with ranked company opportunities, decision receipts, dismissal, and task creation
728. Scenario Lab catalog and scenario-detail inspection
729. Governed scenario execution with assumptions, evidence, simulated agents, timeline, recommendations, economics, and created tasks
730. Unified company search across tasks, agents, projects, goals, memory, run activity, connectors, routes, and recent searches
731. Local-cloud sync conflict preview — **Label/Prototype**: the current page mutates local component state and does not activate a server sync
732. Human-access requests, explicit join decisions, invite links, company selection, and shared-work entry
733. Voice-to-verified-task intake with editable transcript, cleaned command, explicit action, task/note/run evidence, and approval-intent recording
734. Openvid Studio handoff with deliberate capture, speaker brief, external editor, and task-scoped workspace import — **Optional/Partial**
735. Source-first Website Studio that creates a governed task, runs the web-clone workflow, and links task/run evidence — **Optional**

## Additional registered Company OS tools — Live / Uncommitted where noted

Items 226–250 named only 25 registered `company_*` tools. The authoritative
`register_all_tools` composition contains these additional 37 Company OS tools.
Database table names, schema fields, test-only future names, and the deliberately
excluded `company_tool_scope_store` are not counted as tools.

736. Company URI resolution tool — `company_uri_resolve`
737. Evidence-bounded web extraction tool — `company_web_extract`
738. Integration discovery tool — `company_integration_discover`
739. Governed integration import tool — `company_integration_import`
740. Beads insight tool — `company_beads_insight`
741. Daemon/work-package validation tool — `company_daemon_validate`
742. Daemon installation tool — `company_daemon_install`
743. Daemon wake-payload tool — `company_daemon_wake`
744. Workflow-to-Beads compilation tool — `company_workflow_compile`
745. Workflow diagnosis tool — `company_workflow_doctor`
746. Governed workflow trigger tool — `company_workflow_trigger`
747. Halo trace-to-improvement report tool — `company_halo_trace_report`
748. Context Canvas branch tool — `company_context_canvas_branch`
749. Plan materialization tool — `company_plan_materialize`
750. Validation work-claim tool — `company_validation_claim`
751. Validation-claim heartbeat tool — `company_validation_heartbeat`
752. Validation completion tool — `company_validation_complete`
753. Validation failure tool — `company_validation_fail`
754. Validation claims listing tool — `company_validation_claims_list`
755. Schema catalog tool — `company_schema_catalog`
756. Schema-evolution proposal tool — `company_schema_evolution`
757. Company memory-search tool — `company_memory_search`
758. Company memory-append tool — `company_memory_append`
759. Company file-ingestion tool — `company_memory_ingest_file`
760. Company web-ingestion tool — `company_memory_ingest_web`
761. Company memory-artifact listing tool — `company_memory_list_artifacts`
762. Persona sidecar status tool — `company_persona_sidecar_status`
763. Retrieval-program execution tool — `company_retrieval_program_run`
764. Snapshot-session execution tool — `company_snapshot_session_run`
765. Isolated workspace-session execution tool — `company_workspace_session_run`
766. Dynamic-workflow execution tool — `company_dynamic_workflow_run`
767. Scenario execution tool — `company_scenario_run`
768. Governed decision solver — `company_decision_solve` — **Uncommitted** with the current decision-engine crate
769. Browser-snapshot capture tool — `company_browser_snapshot_capture`
770. Generated Company OS command dispatcher — `company_os_command`
771. Sensor-park execution tool — `company_sensor_park_run`
772. Bounded company operating-context tool — `company_operating_context`

## Bottom-up API and control-plane families — Live / Partial / Lab

The HTTP tree contains 135 company-scoped route families. Most are transports
for entries already listed above; the following are distinct product contracts
that the top-down list did not name clearly enough.

773. Company Passport start, reviewed-answer, prepare, authority-confirmation, and commission flow
774. Console-authorized CLI login with Authorization Code + PKCE, rotating refresh credentials, keychain persistence, device-code login, and revocation on logout
775. Versioned company document-branding and invoice-format profile with Gestion Velora-derived baseline and governed overrides
776. Decision episodes with commands, outcome requests, outcomes, executions, and settlements
777. Improvement episodes with evaluations, promotions, and successor lineage
778. Flywheel choice-class controls, policies, exploration kill switch, promotion assessments, and promotion controls
779. Admission-control policy preview, reason codes, setup requirements, and start/refusal decisions
780. Signed run-capability grants, key generation, inventory, verification, and capability-scoped actions
781. Execution-state prepare/settle protocol with terminal settlement integrity
782. Governed live-run pause, resume, steer, cancel, and status operations
783. Run-fork preparation, branch execution, comparison, and winner selection
784. Workflow-frame timeline, diff, rewind-point, restore, replay, and operation-preview contracts
785. VCS backend/broker, workspace ledger, revision evidence, rewind, broker probe, and supervision
786. Company risk-posture read/update and policy composition
787. Native-action approval requests and signed decision route
788. Desktop observation and bounded computer-action control plane with adapter readiness, immutable frames/snapshots, settlement, and receipts
789. Diagnostic ingestion, revision identity, recurrence/regression/fixed lifecycle, and evidence links
790. Agent-channel creation, immutable messages, acknowledgements, presence, moderation, and visibility history
791. Human-access request, review, approval/refusal, invitation, and membership handoff
792. Company context-repository ensure, publish, and revision-backed context distribution
793. Context-map proposal, evidence preview, and governed promotion
794. CCIR registry and ingest path for canonical company-context interoperability records
795. Extension registry, artifacts, state, effects, trust, transport, provider authority, and telemetry
796. Extension lifecycle negotiation, rollout, disablement, and policy-controlled activation
797. Feature-gated WASI Component extension execution with an SDK/runtime boundary
798. Governed gateway inbound intake and claim/complete outbox delivery
799. Operator inbox with durable attention items and action context
800. Customer records, customer requests, and request-to-task promotion
801. Email management control plane, operator queue, governed reply proposals, and recorded decisions
802. Family-qualified terminal, run-event, governance, and spend receipts with canonical hash/chain verification where supported
803. Task and run projection replay verification with drift classification and redacted evidence
804. Company-skill validation, proposal, version history, promotion, and rollback gates
805. MCP connector registry, trusted source lifecycle, resources, prompts, tool discovery, and elicitation
806. OpenAPI/MCP tool-source ingestion and built-in tool seeding
807. Company credential storage, encryption, rewrap, redaction, broker handoff, and scoped credential-service boundary
808. News-feed source policy, digest generation, stored digest history, and fallback generation
809. Dead Star contributor and royalty-event persistence with explicit settlement
810. Governed business-data sources, analytics runs, data-quality runs, intelligence dashboards, and database-preview promotion
811. Model test, parity-check, governance, adoption, provider binding, and exact-model evidence
812. Sentinel event intake, do-not-revert checks, and policy-visible safety findings
813. Trace-router route decisions, deltas, activation, review, version rollback, and export
814. DSH adaptation preparation, validation, promotion, and disablement
815. Quality-ratchet evaluation and release gate
816. Setup-readiness and go-live checklist projections
817. Recovery-execution history plus Beads projection proofs and durable outbox operations

## MCP and operator CLI surfaces — Live in tree / package unpublished

818. Dedicated Company OS MCP server over stdio
819. Stateful Streamable HTTP MCP transport for remote clients, including Grok-compatible deployment
820. Default read-only remote allowlist with explicit mutation enablement and strict confirmation
821. One-command model-free companion connection for Codex and Claude hosts
822. Company Passport commissioning exposed conversationally through MCP
823. Scoped `companyos` CLI login, status, logout, device flow, doctor, and completion support
824. CLI task list/create/assign/run/state/cancel and paginated task/run event commands
825. CLI/MCP `ps`, `inspect`, `what`, `why`, `timeline`, `diff`, `preview`, `rewind`, `replay`, and `steer` run-debugging surface
826. CLI/MCP successor-fork preparation and winning-branch selection
827. Approval inbox, approval presentation binding, and confirmed decision commands
828. Receipt list/show/verify plus task/run verification commands
829. Quality-pack, bounded quality-context, and promotion-preview MCP tools
830. Optional private-corpus search returning bounded, redacted, untrusted evidence with hashed provenance
831. Separate default-denied Desktop MCP server exposing only `company_os_desktop_observe` and `company_os_desktop_computer`
832. Desktop MCP immutable-frame/snapshot binding, one-action limit, allowed-bundle targeting, redirect refusal, adapter-generation pinning, and post-success readiness evidence

## Operator, proof, package, and skill assets — Live / Optional

833. Startup, shutdown, first-run, local-auth, active-binding, live-check, and new-operator smoke scripts
834. Backup/restore, WAL archiving, point-in-time recovery drill, retention, and data-lifecycle operator tooling
835. Tenant-isolation, mutation-auth, receipt-coverage, reconciliation, event-provenance, and ledger-role adversarial proofs
836. Capability graph/proof generation, maturity attestation, market-readiness, release-admission, supply-chain, and distribution-hardening gates
837. Provider broker, run-grant signer, provider-evidence recorder, credential-boundary proof, and causal subscription-bridge tests
838. Desktop installer, checksum-pinned RTK bundling, artifact download, capability gate, native doctor, packaging contracts, and live smoke tooling
839. Evaluation/meta-harness, quality-verdict, benchmark, LongMemEval, native-eval, and release-lane operator suites
840. First-party skill pack covering context engineering, ColGREP, document parsing/sandboxing, browser verification, private-corpus recall, GEPA, web cloning, approved workflow patterns, Codex loops, memory, and Company OS closed-loop operation

**Additional release and hardening limits.** The desktop working-tree inventory
does not override its release gate. Signed/notarized public distribution,
production loopback-RPC authentication, reduced-motion completion, E2EE, mobile
parity, and any management-plane route still marked proposed or preview remain
outside a release-supported claim.

---

## Keeping this true

`docs/company-os/supported-capabilities.json` already carries the right shape — capability id, surface, a defined status vocabulary, and an `evidence[]` array the release gate reads. This catalog is the same information written by hand without per-entry evidence pointers, which is how "Live" drifted. Grow that JSON to the roughly 450 product-level capabilities represented here and generate this document from it; until then, this file is the status-labeled inventory of implemented, optional, planned, withdrawn, and missing surfaces, while the JSON remains the only source for what is release-supported.
