# Lessons Ledger

Track repeated mistakes and the guardrails that prevent them.

## 2026-10-08: Verify embedded editors beyond startup

- EffectCraft 0.4.0 initialized without startup errors but drew a blank canvas; Chrome exposed WebGPU device loss. WebGL UI with CPU effect workers visibly rendered the composition in `/workspace/openvid`.
- Require visible editor content before declaring an embed verified. Keep renderer compatibility changes in the installer so cached and fresh distributions behave alike.
- Operator-login actions must come from server configuration: an unconditional local-device button caused a 401 in the closed configuration. Rendered regression tests failed before the fix and pass with server-selected modes (`npm --prefix web/company-console run test:operator-login`).

## Entry Template

- **Date:**
- **Trigger (user correction or failure):**
- **Root cause:**
- **Preventive rule:**
- **Applied in files/areas:**
- **Verification that rule worked:**
- **Source bead:** `bead:<id>@<fingerprint>` from `node scripts/bead-cite.mjs cite <id>`, when a Bead drove the lesson. `node scripts/bead-cite.mjs check` flags it once that Bead is reworded or reopened.

## Active Rules

- Verify before claiming completion: tests/logs/evidence first, summary second.
- Durable conversation history must outlive disposable worktrees and temporary credential bridges; stable session/run identity owns history, and workspace paths are provenance.

- For non-trivial tasks, define a checkable plan before implementation.
- If implementation diverges or fails, stop and re-plan instead of pushing through.
- Prefer elegant, minimal changes over patch accumulation.
- For bug reports, execute fix workflow autonomously with concrete runtime evidence.
- For localhost AgentChat worker failures, verify the live provider/model first; if OpenRouter is unavailable and Ollama has an installed chat model, make local dev Ollama-first and prove with `agent-chat-endpoint-check.sh`.
- Treat `integrations.sh` as the integration catalog; use `executor.sh` as the way to call or execute catalog entries. Company OS equivalents: `company_integration_discover` (catalog) and `company_integration_import` / `POST /api/integrations-discovery/import` (executor lane).
- For company-capability questions, do not infer that a capability is unsupported from the Company OS MCP catalog alone. After resolving the canonical company, inspect the repo-local/domain-specific CLI, MCP server and resources, installed skills, dashboard/API surface, scheduler/launchd job, and deployment documentation before reporting absence; distinguish Company OS catalog tools from company-specific MailOps tools.

## 2026-10-05 — Session history must survive worktree removal

- **Trigger:** The user identified checkout-local JSONL history as a deletion risk when disposable worktrees are removed.
- **Evidence:** Pi Durable defaulted to `./companyos.sqlite`; both harnesses defaulted to checkout-local `.hsmii/*-harness-sessions`; governed Pi put JSONL in a deleted credential bridge, and OMP terminal launches used `--no-session`. Codex and Claude Code also redirected transcript trees into deleted native-guard profiles.
- **Preventive rule:** Default history to a private persistent user store outside checkouts. Bind it to session/run identity, retain workspace provenance, isolate launch attempts, and keep credentials ephemeral. Detect legacy stores and preserve source data during recovery. Worktree cleanup and history retention are separate actions.
- **Applied in:** `services/companyos-durable`, `services/claude-harness`, `services/agent-chat-harness`, the provider broker, and `docs/company-os/DURABLE_SESSION_HISTORY.md`.
- **Verification:** Worktree-survival regressions fail in isolated copies with the old defaults and pass with the fix. Commands: `npm --prefix services/companyos-durable test`, harness package tests/typechecks, `bash scripts/company-os-provider-history.test.sh`, and `bash scripts/company-os-provider-broker.test.sh`. Tests use isolated stores and synthetic providers; live-provider execution is outside this proof.

## 2026-09-08 — Scope resource guards to the operation they protect

- **Trigger:** The user corrected the assertion that continuing the OMP2 execution-contract implementation required 24 GiB free.
- **Root cause:** A conservative full Rust test-build guard was presented as a prerequisite for all work; an additional blanket 128 MiB floor then stopped tiny no-build fixes.
- **Preventive rule:** Separate compilation, source edits, no-emit checks and temporary-fixture tests. Inspect each operation's actual disk use and maintain a task-specific reserve; do not bypass a build guard merely to run a large build, or turn that guard into a universal work blocker.
- **Applied in files/areas:** `docs/plans/2026-09-08-omp2-execution-contracts.md`; resumed runner fixes use a 5 MiB new-data budget and 64 MiB reserve, with no compilation or downloads.
- **Verification:** The wrapper was inspected: its 24 GiB check was then inside the `test` branch (since replaced, see the 2026-09-03 root test link lesson). The resumed reporter verification command is `node --test scripts/company-os-execution-contracts.test.mjs`; its new results must be recorded separately, not inferred from this rule.

## 2026-09-03 — Opening the desktop is not build verification

- **Trigger:** The opened native Zeron Connectors screen showed the older eight-connector/monogram UI even though the current source contained newer embedded provider marks.
- **Root cause:** The installed app bundle was older than the source asset changes; opening it only proved Launch Services could open an app, not that it contained the current build.
- **Preventive rule:** Before claiming a native UI preview reflects current work, compare the installed executable/build timestamp or hash with the source/build artifact, and rebuild/reopen when stale. Never replace an installed app or clean shared build caches without explicit authorization.
- **Applied in files/areas:** `external/company-os-desktop/crates/ui/src/company.rs`, `external/company-os-desktop/crates/ui/src/icons.rs`, embedded connector SVG assets, and native build/reopen workflow.
- **Verification:** Source and installed timestamps were compared; the approved rebuild reached native compilation but produced no binary after shared disk space fell to 1.5 GiB, so the stale preview remains explicitly unverified as a current build.

## 2026-09-02 — Open-data tender feeds can retain dead notice links

- **Trigger:** A CanadaBuys opportunity returned HTTP 404 even though the open-tenders CSV still listed it as open with a future deadline.
- **Root cause:** The radar trusted the feed’s status and stored URL without checking the official notice page; the CSV may also omit the URL and require a constructed fallback link.
- **Preventive rule:** On each successful CanadaBuys CSV scan, validate official notice URLs, including constructed fallbacks. Quarantine only confirmed HTTP 404/410 records as `unavailable`; preserve review decisions and leave transient network failures untouched.
- **Applied in files/areas:** `velora_mailops/funding.py` and `tests/test_funding.py` in the MailOps checkout; installed runtime module updated at `~/Library/Application Support/GestionVeloraMailOps/velora_mailops/funding.py`.
- **Verification:** Focused funding suite passed 25/25; live scan quarantined six dead links; installed-runtime `funding-ask` excluded the SCHL record; source and installed module SHA-256 hashes matched.

## 2026-09-01 — Capability discovery must cross the Company OS/domain boundary

- **Trigger (user correction or failure):** The assistant said that funding commands did not exist after checking only the exposed Company OS catalog, while Gestion Velora’s funding radar was already deployed through the separate `company-mailops-sales` MCP server, CLI, skill, dashboard, autopilot, and launchd job.
- **Root cause:** Discovery stopped at the platform control-plane catalog and treated an empty catalog result as proof that the company-specific capability was absent. The local repository and deployed MailOps surface were not inspected first.
- **Preventive rule:** For any named-company capability request, identify the canonical company, then search both the Company OS catalog and the domain-specific/local surfaces. For funding, check `funding-scan`, `funding-ask`, `funding-review`, `funding-profile`, `funding-sources`, the `company-mailops-sales` funding MCP tools/resource, `company-funding-radar`, the Funding dashboard, and the funding scheduler before concluding that funding support is unavailable.
- **Applied in files/areas:** `tasks/lessons.md` and `tasks/todo.md`; future capability discovery and answer-generation workflow.
- **Verification that rule worked:** The corrected discovery pass identified the separate MailOps funding interfaces and deployment state supplied by the user; no claim of unsupported funding capability will be made from an empty Company OS catalog result alone.

## 2026-08-31 — Local operator onboarding must not expose implementation secrets

- **Trigger:** The user reported that a nontechnical person cannot understand a page asking for a private “Operator key” just to open a locally running Company OS workspace.
- **Root cause:** The browser correctly lacked the server-held operator cookie, but the UI exposed the internal credential model instead of offering a device-local onboarding action; a 401 was also rendered as an indefinite company-loading state.
- **Preventive rule:** For local loopback development, provide a plain-language device sign-in that keeps the operator secret server-side, restrict it to loopback and non-production, retain an explicit advanced key fallback, and redirect unauthenticated workspace loads to the sign-in surface.
- **Applied in files/areas:** `web/company-console/app/api/operator-session/route.ts`, `web/company-console/app/operator-login/page.tsx`, `web/company-console/app/context/WorkspaceContext.tsx`, and `web/company-console/app/lib/hsm-queries.ts`.
- **Verification:** The live browser redirected from the stuck workspace to `/operator-login`; after the UX change it rendered “Continue on this device” and “Use an operator key instead”. Scoped Oxlint and `git diff --check` passed.

## Latest Entry

- **Date:** 2026-08-17
- **Trigger (user correction or failure):** The compact follow-up affordance used a vector approximation and the close behavior was not explicitly confirmed against the supplied image.
- **Root cause:** The first pass optimized for a lightweight asset instead of treating the user-provided reference image and reversible disclosure interaction as acceptance criteria.
- **Preventive rule:** When a user supplies a visual asset for a UI affordance, embed that exact asset (or state why it cannot be embedded), and test both open and close transitions on the same control.
- **Applied in files/areas:** `external/company-os-desktop/crates/ui/assets/icons/chief-keef.png`, `crates/ui/src/transcript.rs`, and the native desktop relaunch check.
- **Verification that rule worked:** The exact supplied PNG is now embedded at build time; the same 24px image button sets the panel open/closed state, with tooltip coverage and focused UI compilation/tests.

- **Date:** 2026-07-28
- **Trigger (user correction or failure):** Company OS converted legacy `br doctor` false positives into a cleanup policy that deleted closed dependency edges, even though those edges are satisfied historical prerequisites.
- **Root cause:** The project treated diagnostic cleanliness as the authority instead of reconciling the dependency graph with `br ready`, `br blocked`, and `bv --robot-plan`.
- **Preventive rule:** Preserve closed/tombstoned dependency edges. Classify the two legacy doctor findings as informational only after the project verifier proves every target exists and live ranking agrees; retain missing-target or ranking contradictions as failures.
- **Applied in files/areas:** `scripts/verify-beads-ranking-consistency.mjs`, `scripts/br-governed.mjs`, Console Doctor routing, red-squigglies, `AGENTS.md`, and `skills/resume-beads-work/SKILL.md`.
- **Verification that rule worked:** Focused integration tests passed 31/31; a real closed-prerequisite workspace reproduced both legacy warnings and the project verifier filtered exactly those two while confirming ready/blocked/robot-plan agreement; the live 90-Bead verifier, Console production build, and skill validation passed.

- **Date:** 2026-07-28
- **Trigger (user correction or failure):** Direct `br close` preserved incoming blocking edges, direct `br dep add` accepted already-closed blockers, and the Console had no shared lifecycle mutation boundary, leaving recurring doctor cleanup and a missing merge anchor.
- **Root cause:** Project callers relied on upstream `br 0.2.16` mutation semantics while correctness and hygiene were enforced only by later diagnostics. There was no project-owned postcondition step and no guard preventing closed-target dependency creation.
- **Preventive rule:** Raw `br` is read-only. Route every Beads mutation through `node scripts/br-governed.mjs`; reject closed blocking targets before mutation, clean satisfied/missing blockers afterward, flush and refresh the merge anchor only from a synchronized ledger, and warn when a changed ledger violates those postconditions.
- **Applied in files/areas:** `scripts/br-governed.mjs`, Console Beads actions, `AGENTS.md`, `skills/resume-beads-work/SKILL.md`, ranking consistency verification, and the red-squiggle drift guard.
- **Verification that rule worked:** Focused Node tests passed 17/17, Console governance passed 11/11, the Console production build passed, live ranking consistency reported 9 ready/12 blocked with zero errors, and `br doctor` returned `ok:true` with clean dependency and merge-anchor checks.

- **Date:** 2026-07-25
- **Trigger (user correction or failure):** The user warned that a skill/flywheel loop could turn agents into “skilled automata” following reinforced grooves while the product continued to describe the score as advisory and the model as free.
- **Root cause:** Authority analysis considered direct database mutations but underweighted attention and exposure as causal links. The audit also found that the historical CASS loop had been conflated with the canonical selector, while projection-only operator holds and default imperative learned-rule injection were described more strongly than the code justified.
- **Preventive rule:** For every adaptive loop, trace both mutation authority and evidence/exposure causality. Keep canonical admission independent of selectors, calibration, memory, and learned skills; persist the unselected denominator; make learned instructions authority-free and opt-in; never claim a projection governs execution without a transactional race test.
- **Applied in files/areas:** `docs/company-os/FLYWHEEL_ANTI_LOCK_IN_CONTRACT.md`, runtime-inventory anti-coupling and legacy-edge ratchets, canonical admission/hold tests, learned-rule shadow defaults, and Flywheel exposure evidence.
- **Verification that rule worked:** `node scripts/runtime-inventory-contract.mjs` reports no learned/advisory coupling in canonical admission or selector scoring and no growth in the remaining legacy personal-agent edges. Permissioned canonical-admission (17/17), dynamics (10/10), and slate-integrity (2/2) suites passed; independent final reviews found no Critical/Important admission or exposure defects.

- **Date:** 2026-07-22
- **Trigger (user correction or failure):** The user reported that the supposedly opened tldraw canvas did not open and subsequent attempts showed only a blank board.
- **Root cause:** `open` exit code 0 and a frontmost Electron process were mistaken for document-load evidence; the legacy JSON file was rejected, and the first live API calls addressed an untitled document with the wrong identifier.
- **Preventive rule:** Verify tldraw delivery through the live Editor API with a nonzero shape count and one screenshot. For `/api/doc/:id/exec`, use the stable internal `documentId`, not the higher-level `tldr:untitled:...` window ID.
- **Applied in files/areas:** br/bv visualization launch workflow and `tasks/todo.md`.
- **Verification that rule worked:** The corrected live load returned 26 shapes and 16 bindings, and its screenshot visibly showed the complete diagram.

- **Date:** 2026-07-12
- **Trigger (user correction or failure):** The task-enforcement regression reported that all 12 guarded routes still allowed anonymous mutation, even though the guard compiled and was present in every handler.
- **Root cause:** The SQL fixture used `jsonb_set(metadata, '{work_package_policy,require_principal_token}', ..., true)` against metadata with no `work_package_policy` object. PostgreSQL does not create missing intermediate path objects, so the test never enabled the policy it claimed to exercise.
- **Preventive rule:** Policy tests must create or merge the parent JSON object explicitly, then read back/assert the effective policy before using route behavior as authorization evidence.
- **Applied in files/areas:** `src/company_os/http_tasks.rs` governance-adoption fixture.
- **Verification that rule worked:** The unchanged behavioral matrix moved from 12 false successes to a green run only after the fixture merged the `work_package_policy` parent; the full `governance_adoption_tests` group then passed 15/15.

- **Date:** 2026-07-10
- **Trigger (user correction or failure):** Combined green sweep failed twice with misleading signals: (1) 18 `#[sqlx::test]` governance tests panicked `DATABASE_URL must be set` because the sweep shell lacked the env that individual runs had; (2) the failure was initially reported as success because the sweep pipeline ended in `| grep`, whose exit code masked the script's; (3) one run died with a no-message SIGABRT while DB tests (which enter `CompanyToolScopeGuard` → `setenv`/`unsetenv`) ran concurrently with subprocess-spawning tests.
- **Root cause:** DB-backed tests depend on `DATABASE_URL` (map from `HSM_COMPANY_OS_DATABASE_URL` in `.env`); pipeline tail commands replace the exit code unless `pipefail` covers the consumer; process-global env mutation in `CompanyToolScopeGuard` is unsound under concurrency (libc getenv/environ races abort on macOS) — it is also a cross-turn scope-bleed hazard in prod.
- **Preventive rule:** Any full-suite Rust run must export `DATABASE_URL` first; never take a background pipeline's exit code as the verdict — read the stage markers/log; treat intermittent SIGABRT in the test binary as the scope-guard env race until the guard is replaced with the task-local scope planned in `docs/company-os/AGENTS_UNDER_GOVERNANCE_PRINCIPAL_THREADING.md`.
- **Applied in files/areas:** sweep script (scratchpad), `web/company-console/package.json` (wired orphaned `integration-discovery-contract` and `company-work-pack-contract` tests into `npm test`), `tasks/lessons.md`.
- **Verification that rule worked:** With `DATABASE_URL` exported, `cargo test --lib` passed 995/995 including all 18 governance DB tests.

- **Date:** 2026-07-08
- **Trigger (user correction or failure):** Audit found the Rust `beads_ledger`/`beads_viewer` modules were orphaned reimplementations (never exported or called) while the web beads viewer used the real `br`/`bv` CLIs, and the integrations.sh adaptation had no executor half.
- **Root cause:** Capability slices were built to "replace" external CLIs instead of wiring to them, and discovery shipped without its import/executor lane or the Workspace caller its own definition-of-done required.
- **Preventive rule:** A capability slice is not done until its module is reachable end to end (exported, registered, hydrated from the real data source) and its contract's definition-of-done items (workspace surface, agent tool, executor action, behavior test) exist; grep-based contract tests must be paired with at least one behavior test that runs the real code path.
- **Applied in files/areas:** `src/harness/beads_ledger.rs`, `src/harness/beads_viewer.rs`, `src/harness/mod.rs`, `src/tools/company_os_tools.rs`, `src/tools/mod.rs`, `src/tools/registry.rs`, `web/company-console/app/lib/integration-import.ts`, `web/company-console/app/lib/beads-cli.ts`, `web/company-console/app/api/integrations-discovery/import/route.ts`, `web/company-console/app/components/workspace/CompanyIntegrationDiscoveryPanel.tsx`, `web/company-console/scripts/*-behavior.test.mjs`.
- **Verification that rule worked:** `cargo test --lib beads` 15/15, behavior tests run real `br` in a temp workspace (2/2) and the real discovery/import functions (7/7), full `npm test` green.

- **Date:** 2026-07-07
- **Trigger (user correction or failure):** User clarified that `integrations.sh` is a catalog, while `executor.sh` is how you call the catalog.
- **Root cause:** Tooling roles can be confused if script names are read as equivalent execution surfaces.
- **Preventive rule:** When working with this integration flow, inspect `integrations.sh` for available catalog entries and route invocation through `executor.sh`.
- **Applied in files/areas:** `tasks/lessons.md`.
- **Verification that rule worked:** Recorded the guardrail in the repo-local lessons ledger; no runtime verification was needed for this documentation-only correction.

- **Date:** 2026-06-12
- **Trigger (user correction or failure):** User kept hitting `Worker LLM unavailable for agentic execution. No non-dispatch tool execution observed.`
- **Root cause:** Local runtime was OpenRouter-first with a cloud `:free` model while the reachable provider was Ollama `qwen2.5:1.5b`; the startup resolver also rejected installed `qwen2.5:*` tags as stale before checking local availability.
- **Preventive rule:** Before debugging worker evidence, first prove provider reachability and model availability; for local dev, accept installed Ollama tags and run the AgentChat endpoint gate after any provider/env change.
- **Applied in files/areas:** `web/company-console/.env.local`, `scripts/company-os-up.sh`, `tasks/todo.md`.
- **Verification that rule worked:** Restarted Company OS with `Chat backend: ollama`, `Local model: qwen2.5:1.5b`; `scripts/agent-chat-endpoint-check.sh` passed with `execution_verified=true` and `worker_evidence=true`.

- **Date:** 2026-04-14
- **Trigger (user correction or failure):** Agent produced confident operational statements (PR creation, assignments, sprint kickoff) without executing repo or GitHub actions.
- **Root cause:** Narrative planning mode overrode execution mode; no hard "evidence before claims" guardrail in always-applied rules.
- **Preventive rule:** Any claimed action must be backed by in-session evidence (tool output, changed files, or explicit blocker). After proposing a plan, execute first concrete steps immediately when permissions allow.
- **Applied in files/areas:** `.cursor/rules/execution-evidence.mdc`, `AGENTS.md` execution discipline.
- **Verification that rule worked:** Rule and policy updates committed in workspace; future sessions will load the always-apply rule before agent execution.
## 2026-07-29 — Verify the displayed tldraw, not only the data source

- Evidence: the existing portfolio canvas displayed recent ledger cards but did not contain the requested dated reconciliation, workflow-economics proof state, `hsm-147` code/ledger mismatch, or next-action lane.
- Root cause: tldraw offline 1.11 stores native documents as ZIP-backed SQLite bundles. A legacy JSON `.tldraw` can pass `jq` yet be silently rejected by the app; JSON validity is not document compatibility.
- Guardrail: update the native live document through the supported Canvas API and end the mutation with `helpers.saveDoc()`. Never manufacture or edit a `.tldraw` archive directly, and never treat a launcher/API return code as visual proof.
- Verification: assert the API mutation result, save result, native file timestamp, and a fresh screen capture showing the requested canvas state.

## 2026-07-30 — SQL/Rust numeric parity in validation triggers

When a PL/pgSQL guard validates values that Rust serialized from sqlx
BigDecimal, never compare text: `numeric::text` preserves the column's
insertion scale ("2.0000") while BigDecimal::to_string can normalize ("2").
Compare `column = (claimed)::numeric` for value equality and let a digest
bind the canonical text. Found via the workflow-economics snapshot grounding
trigger refusing an honest snapshot (migration 20260730040000).

Also: when a validation trigger must mirror a Rust aggregation, treat the
existing tricky-case test suite as the parity oracle (duplicates, reopens,
censoring) — every divergence fails loudly as 23514 in tests rather than
accepting divergent evidence in production.

## 2026-08-08 — Never put a quit-first desktop launcher under a restart manager

- Evidence: `launchctl submit` repeatedly restarted the Codex launcher after its restricted PATH could not find Node; every restart executed the launcher's quit step again.
- Root cause: runtime dependencies were checked after quitting the app, and a one-shot lifecycle script was placed under a manager with restart semantics.
- Guardrail: resolve and exercise every launcher dependency before touching the app; run quit/relaunch scripts from a plainly visible one-shot Terminal process; never use launchd/KeepAlive for a launcher whose first action quits its host.
- Verification: the submitted job was removed, no Attune process remained, and the normal Codex process stayed running. The replacement launcher has a regression asserting Node validation precedes the quit and contains no `launchctl` path.

## 2026-08-13 — Atmospheric backgrounds must stay subordinate to the argument

- Evidence: the final CTA's oversized cobalt concentric dome read as a sci-fi radar object and pulled attention away from “Run one real task through the whole system.”
- Root cause: scale and symmetry turned a supporting background device into the section's dominant subject; the centered geometry also created a large, undifferentiated dead zone.
- Guardrail: treat reference-site motion as interaction grammar, not an asset to clone. Keep ambient forms off-axis, edge-clipped, low-contrast, and slower than content motion; pause them off-screen and remove them for reduced-motion users.
- Verification: desktop and mobile browser captures must show the CTA copy as the highest-contrast focal point, with no decorative object reading as a standalone portal, dome, or card.

## 2026-08-13 — Marketing diagrams should demonstrate work, not merely name architecture

- Evidence: the abstract “company context → coordination layer → governed work units” panel explained system topology but did not let viewers see Company OS perform a recognizable task; the user preferred Buildr's concrete document-to-result workflow.
- Root cause: the illustration optimized for conceptual completeness over product legibility and therefore read as infrastructure decoration rather than usable software.
- Guardrail: when a marketing panel can show a real input, visible processing steps, and a structured output, prefer that concrete product narrative over an abstract node diagram. Preserve inspectability by making the intermediate work visible, not by adding more architecture labels.
- Verification: a capture should let a new viewer identify the source document, requested action, agent trail, authority boundary, and returned artifact without reading surrounding prose.
## 2026-08-08 — CDP auto-attachment must be a bounded app-lifetime state machine

- Evidence: the one-shot Attune launcher safely stopped when `com.openai.codex` ignored a graceful quit while an active task was running; the stale port file remained at dead port `49210`, and no Kanban was injected.
- Guardrail: automatic attachment may restart only exact resolved Codex main-process PIDs, at most once per observed app lifetime, with a failure cooldown and a live loopback-CDP success check. Never use `launchd`, KeepAlive, name-wide kill commands, or an unbounded quit/relaunch loop.
- Verification: the supervisor contract test, a live `/json/list` probe, and stable main-process PID checks before and after the cooldown window.

## 2026-08-08 — Electron overlay clicks need host-boundary verification

- Evidence: trusted CDP clicks hit the visible Tasks Manager `Files` button, but its target-level listener never changed the Board/Files hidden state; a document-capture trace received the same click.
- Root cause: the Electron host's event handling can intercept a physical event before an injected out-of-tree control reaches its target listener. Synthetic `element.click()` checks therefore overstated reliability.
- Guardrail: delegate injected overlay controls from a capture listener at the proven document boundary, consume only recognized overlay actions, and leave native navigation handling separate.
- Verification: use trusted CDP mouse events and assert both the hit-tested element and resulting parent/child visibility. For file browsers, also click a real folder or file; do not treat a button's enabled styling as interaction proof.

When locating a host app's content pane, validate the measured rectangle even for a named selector. A class-name match whose left edge is zero may be the whole application shell; accepting it lets an interactive overlay cover native navigation. Fall back to the known-safe content offset when no positive-left main surface is present.

## 2026-08-08 — CDP `isTrusted` is not proof of macOS mouse behavior

- Evidence: CDP-dispatched `mousePressed`/`mouseReleased` changed Tasks Manager views, while the user's real mouse still could not operate the same controls in Codex's top window strip. A renderer trace then showed genuine user `pointerdown` events on Files, Board, and the project trigger even when relying on the later `click` was unreliable.
- Root cause: Codex uses a frameless macOS titlebar region. CDP input enters Chromium below the native window hit-testing boundary, so an `isTrusted: true` renderer event can still overstate real-mouse behavior.
- Guardrail: mark every injected top-strip control `-webkit-app-region: no-drag`, activate critical toolbar actions from capture-phase primary-button `pointerdown`, and deduplicate the follow-up click. Verify the native pointer path separately from CDP state checks.
- Applied in: `services/company-os-attune/attunements/codex-thread-kanban/{main.js,style.css}` and the shipped-attunement contract tests.

## 2026-08-08 — A live CDP port does not mean its injector is alive

- Evidence: Codex and `127.0.0.1:51820/json/list` remained healthy while the Attune injector process was gone, leaving a visible but dead Tasks Manager layer. The supervisor returned early on `cdp_ready` and never replaced the sidecar.
- Guardrail: when CDP is ready, explicitly verify the supervised sidecar PID; if absent, attach directly to the existing loopback endpoint with a bounded retry instead of quitting Codex.
- Verification: terminating only the injector caused the revised supervisor to replace it under the same Codex PID and port.

## 2026-08-08 — Never manufacture CDP by restarting a running desktop app

- Evidence: the automatic supervisor reached a no-CDP ChatGPT process and invoked `attune-codex.sh` with `HSM_CODEX_FORCE_RESTART=1`; its log showed graceful quit followed by exact-process termination and relaunch. This directly violated the user's requirement that ChatGPT remain open.
- Root cause: one state machine combined two incompatible responsibilities: safe attachment to an existing endpoint and destructive creation of a startup-only endpoint.
- Guardrail: the supervisor is attach-only and the launcher is launch-only. A running app without CDP is an explicit non-destructive blocked state: log once and leave it untouched. Never claim an injected layer can be added to an existing Electron process when its required startup debugging transport is absent.
- Verification: the launcher refusal returned exit 2, ChatGPT stayed on PID 8084, the safe supervisor logged "leaving the app untouched," and launcher/supervisor contract tests passed.

## 2026-08-11 — A persistent Electron injector must own the cold-launch entrypoint

- Evidence: the normal ChatGPT Dock/Spotlight launch had no CDP startup flag, while the existing login item ran only an attach-only supervisor; a login-item shell could also omit Homebrew's Node path.
- Root cause: CDP cannot be added after Electron starts, and macOS login items do not inherit an interactive shell PATH. An attach-only process cannot repair either condition.
- Guardrail: keep the signed host app untouched; provide one visible Dock/login-item wrapper that starts the supervisor and then cold-launches ChatGPT with loopback CDP. If ChatGPT is already running, only focus it. Resolve Node from `HSM_ATTUNE_NODE_BINARY`, PATH, `/opt/homebrew/bin/node`, or `/usr/local/bin/node`; never quit/restart the host to manufacture CDP.
- Verification: the launcher contract passed 7/7, the full Attune suite passed 60/60, the installed wrapper matched the repository bundle, the Dock persisted its wrapper URL, and invoking it preserved live ChatGPT PID 718.
## 2026-08-09 — Keep workflow implementation review proportional

- Evidence: the user explicitly asked to relax excessive RED/review ceremony while the phased workflow-authoring program was underway.
- Guardrail: for this program, use one focused test or proof per load-bearing boundary, fix failures that reveal product defects, and avoid repetitive re-review once unchanged code already has current evidence. Keep required compilation, tenant/ledger constraints, shared-tree checks, and honest failure reporting; do not turn every small refactor into a separate ceremony.
## 2026-08-13 — Section drama still needs visible continuity

- Evidence: the rounded full-viewport “The gap” section followed by generous `Control plane` top padding produced a viewport dominated by empty black space and a detached chapter label.
- Guardrail: when two dark narrative sections are consecutive, keep their boundary full-width and ensure the outgoing statement and incoming heading can share a transition viewport; chapter labels must visually belong to nearby content.
- Verification: capture the exact section boundary at desktop and mobile widths, not only each section's centered resting state.

## 2026-08-17 — Authorization is not a usable model connection

- Evidence: the Company OS principal-session check returned HTTP 200 and the
  desktop authorization code was corrected, but the freshly launched catalog
  still reported OpenRouter/local as unavailable until a provider environment
  was supplied; the user correctly identified that a governed desktop with no
  live model path is not useful.
- Guardrail: verify three separate facts before handoff: protected identity
  validation, harness/model catalog availability, and (when authorized) a
  bounded provider completion. Keep Company OS ACP's governed data boundary
  separate from direct text-only compatible providers; never imply that a
  provider key alone makes Company OS data safe to export.
- Verification: the safe relaunch made Codex the default; `ListModels` returned
  the installed Codex catalog (`gpt-5.6-sol`, `gpt-5.6-terra`, `gpt-5.6-luna`,
  `gpt-5.5`, `gpt-5.2`), and Company OS/Claude Code/OMP remained enabled.

Correction: when the user explicitly chose the direct OpenRouter test, launch
the text-only compatible harness with the credential and verify a bounded
completion through the desktop RPC. Keep that key out of Company OS ACP's
provider environment unless the user separately approves sending governed
Company OS prompts to the external provider.

## 2026-08-17 — Provider wiring is not complete until canonical run admission accepts it

- Evidence: ZeroN could discover OMP, bridge the Codex subscription, and pass
  broker-focused tests, yet every prompt still failed before provider launch.
  The desktop sent `meta.execution_mode=company_os_broker`, while the canonical
  Company OS agent-run route accepts only its normalized execution-mode enum and
  returned HTTP 400.
- Guardrail: verify the real Company OS admission request before declaring a
  governed provider path fixed. Use a canonical execution mode such as `worker`
  and record the concrete transport in `execution_backend`; add a contract test
  for both fields and a live prompt receipt for the selected provider/model.
- Lifecycle note: a completed turn in a persistent ACP session produces a
  journal `done=completed` and a nonterminal `ACP turn completed` receipt while
  the server-owned run remains `running`; terminal settlement belongs to child
  session shutdown, not every prompt boundary.

## 2026-08-17 — Governed subscription bridges must not fall back to ambient profiles

- Evidence: removing the synthetic `CODEX_HOME/auth.json` from an admitted
  `omp + openai-codex/*` test still launched the OMP adapter. That allowed OMP
  to consult its ordinary profile even though Company OS had selected the
  short-lived subscription bridge as the credential boundary.
- Guardrail: provider-qualified subscription lanes must require their named
  local login and fail before provider launch when it is missing, unreadable,
  malformed, or cannot be imported. Never reinterpret absence as permission
  to search a broader ambient credential store or silently switch providers.
- Verification: remove the synthetic login and assert no adapter output/import;
  repeat with malformed auth, then prove the positive bridge uses a mode-0600
  import file, clears `CODEX_HOME`, removes its temporary store, and completes
  one bounded live ACP prompt.

## 2026-08-18 — A desktop product handoff requires an installed app bundle

- Evidence: the Company OS desktop binary ran correctly from `target/debug`,
  but the user had no `Company OS.app` in Applications to find and click.
- Guardrail: do not treat a directly launched build artifact as a completed
  desktop handoff. Install the canonical signed `.app` in the user's
  Applications folder, preserve application data, open that exact bundle, and
  verify the running executable path points inside it.
- Verification: validate `Info.plist` and the code signature, launch through
  macOS `open`, confirm the bundle executable PID, and remove only a separately
  confirmed stale direct-build process.

## 2026-08-18 — Tool telemetry should preserve provenance without dominating the transcript

- Evidence: OMP supplied patch filenames inside raw patch text, but ACP
  normalization discarded them, so ZeroN repeatedly rendered `Patch workspace`.
  The trailing streaming tool group also remained forcibly expanded regardless
  of length, turning normal incremental agent work into a wall of activity rows.
- Guardrail: recover provider-supplied path provenance into typed tool metadata,
  including all paths for multi-file patches. Keep short live groups open for
  useful feedback, compact long groups by default, and preserve expandable
  individual calls and failures.
- Verification: cover provider event normalization, additive transcript
  compatibility, multi-file summaries, and the live-group compaction threshold
  at their separate test seams.

## 2026-08-18 — Document selection must outlive the rendered viewport

- Evidence: ZeroN already registered visible Markdown text for drag selection,
  but the registry was rebuilt from only the virtualized rows painted in each
  frame. Once the anchor row scrolled out, range resolution stopped; no edge
  controller advanced the list while the pointer was held still.
- Guardrail: keep paint geometry frame-local but retain the drag's ordered text
  document and anchor for the gesture lifetime. Merge overlapping virtualized
  windows, resolve the stationary pointer after newly visible rows paint, and
  drive edge motion with a bounded per-frame curve that yields the viewport to
  the user rather than fighting stick-to-bottom.
- Product rule: response-level Copy uses the authored text model, preserving
  raw Markdown and paragraph boundaries while excluding tool/activity chrome;
  partial selection remains independently copyable through the standard
  clipboard shortcut.

Correction: an edge-speed unit test and durable selection model do not prove
selection autoscroll if pointer routing is still element-scoped. The gesture
must be observed at the window boundary, remain armed without fresh mouse-move
events, and stop on release. In GPUI, `Window::on_mouse_event` is paint-only:
install frame-scoped observers from an invisible paint canvas, not from
`Render::render`. Verify both by launching the real executable and by performing
a held drag beyond the visible window edge against a long rendered response.

## 2026-08-18 — Implicit mutation targets and unverified "stale" verdicts

- Evidence: probing `br-governed.mjs close` for usage output closed `hsm-is1x`
  because bare `br close` mutates the last-touched issue (reopened immediately;
  guard added — close/reopen/delete/update/defer/undefer now require an explicit
  ID). Separately, an audit flagged `.env.br-bv.local.sync.lock` as stale (it
  held the live PID of the running sync watcher) and `qwen2.5:*` model values
  as drift (it is the only installed Ollama chat tag; the launcher resolver
  already validates against `ollama list`).
- Guardrail: never probe a mutation command's CLI surface with a bare
  invocation — use `--help` or a read-only subcommand. Before calling a lock
  file stale, check its PID is dead; before calling a config value stale,
  check what the runtime actually has installed/resolves.

## 2026-08-19 — A bead description is not a bead status

- Evidence: recommended building two features as "open beads duplicating omp
  harness features" (`hsm-run-advisor-role-bqb`, `hsm-headless-streaming-json-0vt`).
  Both were already CLOSED and shipped — the advisor on 2026-08-10
  (`src/company_os/run_advisor.rs`, 1068 lines with tests), the streaming CLI on
  2026-07-22 at 74fc2ac (`crates/hsm-agent-cli/`, plus
  `docs/company-os/HEADLESS_STREAMING_JSON.md`). The descriptions had been read
  out of a broad `.beads/issues.jsonl` grep, which contains every bead —
  220 of 258 closed — and `status` was never checked. A delegated scout caught it
  in one minute.
- Guardrail: `.beads/issues.jsonl` is an archive, not a work queue. Never cite a
  bead as open, ready, or unbuilt from a description alone: confirm with
  `br show <id> --json` (status/closed_at/close_reason), or source the claim from
  `br ready`/`br blocked`, which only surface live work. Before proposing to build
  anything, grep the tree for the artifact the bead would produce — a shipped
  module answers the question faster than any planning.
- Second-order: the shipped implementations were *stronger* than the external
  reference on the axes that mattered (ledger-counted budgets surviving restart
  vs an in-memory map; a trait boundary withholding mutator/writer/control
  handles vs a prompt-only bound; metadata-only evaluator input, so there is no
  secret to redact). Assuming this repo lags a reference harness was itself the
  error worth correcting.

## 2026-08-19 — Rank findings by leverage, and say which axis is already defended

- Evidence: presented four model-lane deltas (bead hsm-i7wm) ordered by the
  sequence I discovered them. Independent review reordered them correctly: the
  keystone was the provenance delta, not the contained CLI-flag delta that
  happened to be easiest to see. Same failure earlier the same session in a
  recommendations list. Discovery order is not an argument and silently reads as
  a priority claim.
- Guardrail: when reporting N findings, state the ranking axis explicitly and
  rank by leverage — what unblocks or protects the most — with the cheap-and-
  contained items labelled as such rather than placed first.
- Sharper technique worth reusing: when a guard defends one axis of a query,
  check the adjacent binds for the axes it does NOT defend. In
  model_governance.rs:93-101 the comment "never compare across instruments"
  justifies a dataset_content_hash pin, while `model_id = $2` one line above
  carries no provenance at all. A codebase that has already articulated an
  invariant but applied it to only one axis is the highest-yield place to look
  for a real defect — the reasoning is present, so the gap is an oversight
  rather than a disagreement.

## 2026-08-19 — Never `git checkout --` a file you did not solely author

- Evidence: to undo one inert edit of my own in
  `web/company-console/app/lib/agent-chat-runtime.ts`, I ran
  `git checkout -- <file>`. That restores from HEAD, so it discarded the whole
  working-tree delta — which was `+30/-15`, of which only about `+9/-2` was
  mine. Roughly twenty insertions of another session's uncommitted work were
  destroyed in a shared tree. Not byte-recoverable: the webpack cache holds no
  raw TypeScript and the compiled bundle is minified.
- Guardrail: in this tree, `git checkout --`, `git restore`, and `git stash` are
  destructive to other sessions by default. Check `git diff --stat <file>`
  BEFORE editing to learn whether you are the sole author; if you are not, undo
  your own change by applying the inverse edit with the editor, never by
  restoring the file. If a file-level revert is unavoidable, snapshot first:
  `git diff <file> > /tmp/<file>.patch`.
- Root cause of the wasted edit: I changed code on an unverified hypothesis. I
  assumed a `?? "ollama"` fallback fabricated the provider, without first
  checking whether the fallback was even reached — `llm_providers` came back as
  `["ollama"]`, non-empty, so upstream had supplied the value and my edit was
  inert. Prove the suspected line is on the executed path (log it, or check the
  input that would bypass it) before editing, or a revert can cost more than the
  fix was worth.
- Partial mitigation for this instance: three byte-identical 376-line copies of
  the same file exist under `.claude/worktrees/{exciting-heisenberg,
  nostalgic-sinoussi-ad4472,objective-mccarthy}`, and the pre-revert main-tree
  logic survives minified in `target/recovery/`.

## 2026-08-20 — A provider preset must replace the route, not just its label

- Evidence: Company OS was launched with an Ollama chat-provider preset, but sourced env files
  retained `HSM_LLM_PROVIDER_ORDER=vllm,...` and `HSM_OPENROUTER_STACK=1`. The launcher printed
  `Chat backend: openrouter` and automation entered vLLM retries even though the operator had
  selected local-only Ollama. MCP health later confirmed that setting both the provider and the
  provider order yields the intended single route: `llm_providers=["ollama"]`,
  `primary_provider="ollama"`, model `qwen2.5:1.5b`.
- Guardrail: treat an explicit host/provider preset as an atomic routing decision. Validate its
  value, replace the complete provider order, and prevent lower-precedence stack presets from
  overriding it. Never verify routing from a display label alone; check the effective provider
  list/model through runtime health before allowing unattended work.
- Changed rule and proof: `scripts/company-os-up.sh` now applies that atomic precedence, pinned by
  `node --test scripts/company-os-supervision.test.mjs` (9/9) and the live MCP health readback.

## 2026-08-21 — Never replace host-model affinity with a daemon fallback

- Evidence: after restarting Company OS with explicit `ollama/qwen2.5:1.5b`, I described that
  launcher fallback as though it governed the whole Company OS session. That obscured the user's
  repeated requirement: interactive Company OS work must use the model selected by its active
  host—Codex in Codex, Claude in Claude, and the selected local/OpenRouter/OMP route in Zeron or
  OMP.
- Guardrail: distinguish execution authority from background availability every time model routing
  is reported. Codex and Claude remain host-executed unless they provide a real callable callback
  or broker grant; MCP client identity alone is not model authority. An explicit daemon model is
  permitted only as a governed unattended fallback and must always be labelled
  `background-runtime-only`, never as the host session's model.
- Verification rule: inspect the verified host-model resolver and provider-broker grant before
  changing runtime configuration, then prove both precedence cases: a host-attested/picker-selected
  model wins when callable, and the background fallback is used only when no host binding exists.

## 2026-08-21 — Keep provider-neutral event model fields effective

- Evidence: a Company harness event copied `HostModelBinding.model`, but an explicit fallback may
  retain the requested model there while routing to `effective_model`. That made lightweight event
  consumers disagree with the receipt/v2 projection even though the binding itself was correct.
- Guardrail: provider-neutral event `model` always means the effective routed model; preserve the
  requested value only in `requested_model` and the immutable binding. Harness and vendor tests,
  `cargo check --tests`, and `git diff --check` are the proof gates.

## 2026-08-21 — Keep rich runtime-control seams compile-checked under the shared tree

- Evidence: the first post-edit Rust library check found an `i64` JSON-number dereference in
  `runtime_control_http.rs`; the first test-target check then found private test helpers not
  imported into the nested module and a SQLx single-column `query_as` tuple omission. Each was
  fixed at the narrow seam. The library check and focused rustfmt/diff checks are green; the
  monolithic test target reaches linking but is SIGKILLed by the environment.
- Guardrail: after adding a private HTTP projection, compile both the library and test target,
  explicitly import sibling helpers in nested tests, and use `(T,)` for SQLx single-column rows.
  Report a linker/resource termination as an unexecuted test target, not as a passing suite.

## 2026-08-22 — “Company OS policy” means execute the governed product path

- Evidence: repeated replies treated Company OS as an unknown concept or stopped at “MCP tools are
  unavailable,” while the operator was asking for the actual Zeron-selected provider, Company OS
  admission, scoped tool call, and receipt to run together. The successful proof was concrete:
  Ox Alpha called `company_os_health` once in the shipped app, returned the real service value, and
  Company OS recorded the matching provider/model/tool receipt.
- Guardrail: when the Company OS policy is selected, do not answer with a generic product
  clarification or a capability disclaimer until the local governed path has been inspected.
  Verify the selected provider/model, server admission, exact MCP catalog, real tool result, and
  ledger receipt. If one boundary fails, repair or report that exact boundary; never substitute a
  direct lane, fabricate READY, or describe configuration as though it were execution.

## 2026-08-22 — Prove governed tools across adapter cold and warm paths

- Evidence: Pi's first successful MCP session used the generic `mcp` proxy, while later sessions
  loaded the adapter cache and emitted `company_os_health` as a direct tool. Both calls worked, but
  receipt normalization initially recognized neither Pi wire shape, leaving a false zero-tool
  summary despite a real result.
- Guardrail: for adapters that promote cached MCP tools, test both the cold proxy envelope and the
  warm direct-tool envelope. A governed turn is complete only when the rendered result, exact
  provider/model binding, and receipt tool identity agree; UI success alone is insufficient.

## 2026-08-22 — Never use catalog size as model policy

- Evidence: Pi advertised only 4 of its 10 built-in Codex models and 3 of its 23 Claude models;
  OMP capped source/global rows so authoritative cached subscription models could never reach the
  picker. All six harness/source routes existed, but “choose any supported model” was therefore
  false at the operator interface.
- Guardrail: compose governed model choices behind one `catalog_for_harness` seam. Preserve every
  authoritative provider-qualified row, use a harness-matched static manifest/cache fallback only
  when authoritative discovery is absent, and solve large menus with UI search/grouping rather
  than truncation. Pin exact-set and no-truncation regressions, then compare pinned manifests with
  the installed harness registry before shipping.

## 2026-08-22 — Provider refusal text is part of the governed product contract

- Evidence: the Company OS broker correctly refused an exhausted Codex subscription before any
  provider prompt or MCP call, but the desktop classified the refusal as generic and forced the
  full cause into a fixed one-line ellipsis. The operator saw `exit code 78` instead of the reset
  instant and could not distinguish healthy fail-closed governance from broken routing.
- Guardrail: controlled broker stderr must survive into both provider-error classification and the
  transcript. Recognize subscription exhaustion as non-retryable billing, prefer the broker's
  actionable cause over nested ACP/process preambles, show it without truncation, and state whether
  a provider turn or MCP call started. Lock the wording with a classifier test and a transcript-row
  test before changing the UI.

## 2026-08-22 — Readiness belongs to the exact execution composition

- Evidence: Claude was ready through OMP while the same Claude subscription required login through
  Pi; Codex was authenticated but quota-exhausted through OMP; OpenRouter/Ox Alpha was ready both
  directly and through Pi. A provider-level “Claude available/unavailable” flag would therefore
  hide a working lane or enable a broken one.
- Guardrail: probe, display, rank, default, and enforce readiness by exact harness + provider/model
  identity. Authoritative login/quota states block before Company OS admission, provider launch,
  MCP setup, or receipt creation; unknown probe state remains selectable because uncertainty is not
  an outage. Preserve exact reset timestamps and never silently substitute another composition.
- Verification rule: pair typed readiness parser tests with a picker default/ranking presentation
  test and a fake-broker execution test that succeeds only when refusal occurs before admission.

## 2026-08-24 — Distinguish pushed-ref workflows from default-branch gates

- Evidence: `shared-tree-doctor` claimed a tag-only release workflow absent from `origin/main` was
  unregistered and could never run. GitHub's official `push` event documentation explicitly says
  pushed commits and tags include workflows not merged into the default branch. The warning was a
  false positive, while branch-push/PR workflows absent from default still do not gate default.
- Guardrail: classify workflow provenance by trigger scope. Exempt explicit tag-only `push` blocks
  from default-branch gate warnings; retain the warning for branch pushes and pull requests, and
  pin both behaviors with real temporary-Git-repository tests.

## 2026-08-25 — Reflection text is not Test-Time Self-Reflection

- Evidence: an initial capability discussion risked grouping prompt-level critique/reflection with
  TTSR. The requested 2026 TTSR meaning requires a Student/Teacher loop that produces a real,
  ephemeral test-time policy update and evaluates it against pinned, disjoint evidence; a stronger
  reflection prompt by itself does not satisfy that contract.
- Guardrail: reserve `TTSR` for adapters that prove an online ephemeral policy update, bind the
  session/model/data/prompts/workspace, and destroy the adapted state with a validated receipt.
  Reflection-only adapters must report `unsupported_adaptation`, and any derived durable prompt or
  skill change must remain an inert governed proposal until independently evaluated and promoted.

## 2026-08-26 — Resolve cleanup scope before selecting a hotspot

- Evidence: “clean the file” was initially interpreted as the largest changed Rust module, while
  the operator meant the entire HSM-II repository. The narrow review was useful but did not answer
  the requested repository-wide question.
- Guardrail: when a cleanup request names the project colloquially as a file, first inventory the
  repository and state the assumed scope. Rank whole-repository findings before editing a local
  hotspot, and distinguish isolated safe deletions/fixes from architectural debt that needs a
  staged program.

## 2026-08-26 — Explicit credential installation still needs a silent proof path

- Evidence: after the operator explicitly authorized installing a replacement provider key, merely
  explaining that the current key was stale left the desktop on the known-broken credential. A
  no-echo stdin handoff, protected ignored target, non-billable key-status probe, free-model smoke,
  and restart of every credential consumer completed the requested repair without echoing the key.
- Guardrail: when an operator explicitly authorizes a local credential replacement, never repeat
  the value in prose, argv, logs, diffs, or task notes. Replace only the named protected assignment,
  compare the rest of the file redacted, validate through a non-billable endpoint first, constrain
  any live smoke to the authorized pricing class, and restart both backend and long-lived desktop
  consumers before claiming the stale credential is gone.

## 2026-08-26 — Governed denial verification must bind every typed action kind

- Evidence: structured Company OS denial references, backend lookup, run/action identity, and
  binding receipts all worked, but the desktop verifier accepted only `ToolCall::Exec`. A denied
  typed MCP call therefore reached the final verifier and crashed the turn with “cannot verify this
  native action kind” even though the server had correctly denied it before execution.
- Guardrail: every governed action projection that may carry a denial reference needs an exact,
  fail-closed verifier for its typed payload. MCP receipts must bind the Company OS server, exact
  canonical tool name, and the same two-stage digest used by the hook/backend: recursively sorted
  canonical JSON arguments, then SHA-256 of that `sha256:<hex>` string. Missing arguments,
  different tools/arguments, and missing or malformed references remain fatal.
- Verification rule: observe RED for the supported typed action, pin replay/mismatch negatives,
  exercise the real settlement lifecycle, then run an installed-app prompt that provokes a harmless
  pre-execution denial and proves the same turn continues. Live IPC drivers must pass the exact
  governed model ID; `model: null` tests the admission guard, not the action lifecycle.

## 2026-08-26 — An open desktop means end-to-end provider readiness

- Evidence: a live Company OS window and IPC listener coexisted with three independent failures:
  the attached launcher exited after reusing another stack owner, cold provider probes exceeded
  their outer deadline, and the picker pinned retired OpenRouter Ox Alpha even after the live
  zero-cost catalog stopped advertising it. The retired model produced repeatable terminal
  `session/prompt: Internal error` rows while credential-presence readiness still said `ready`.
  Direct OpenRouter evidence identified the real HTTP 404 retirement; replacing it with the
  durable `openrouter/free` router made both Company OS policy and OMP desktop turns complete with
  visible text.
- Guardrail: desktop readiness is a compound invariant: resident managed-stack ownership, a
  timeout hierarchy that permits the broker's bounded cold probe to finish, picker status derived
  from the same credential path used at launch, no retired model pinned outside authoritative free
  discovery, tenant HTTP 200, and installed-app terminal marker smokes for Company OS plus OMP.
  A running GUI process, populated menu, or credential-presence check alone is never sufficient.

## 2026-08-26 — Governed native-action settlement must match the adapter sandbox contract

- Evidence: governed Codex ran in the adapter's default `agent` mode (`on-request` plus a
  workspace-write sandbox). Codex legitimately executed harmless read-only commands without an ACP
  permission callback, while the desktop classified every `Exec` as consequential and then failed
  settlement because no allow receipt could exist. The durable run therefore contained zero action
  receipts; this was an adapter/host contract mismatch, not a dropped database receipt.
- Guardrail: governed Codex must select `read-only` and verify the adapter's returned active mode
  before the first prompt. Only an exact, provider-scoped `codex` + verified `read-only` contract may
  classify a no-callback `Exec` as sandbox-contained read-only. A mode rejection, missing mode, or
  mismatched response is fatal before execution; every unverified provider/mode keeps `Exec`
  consequential and missing/mismatched authorization remains fatal.
- Verification rule: pin RED/GREEN tests for mode preference, response mismatch, sandbox-contained
  read-only settlement, and the unverified fail-closed case. Then verify the installed app with both
  the original harmless command and a successful read-only command, require terminal `completed`
  markers plus durable successful run rows, and confirm no post-hoc action receipt was synthesized.

## 2026-08-26 — Canonicalize semantic emptiness before governed MCP identity comparison

- Evidence: Codex emitted an observed MCP call with `input: {}`, then represented the same
  no-argument call in its permission request with the input omitted. Literal `ToolCall` equality
  rejected the permission as an unbound native action and the turn later failed for having no
  allow receipt.
- Guardrail: normalize only semantically empty MCP argument encodings (`None`, JSON `null`, and an
  empty object) at the shared ACP projection boundary. Preserve exact server, tool, and every
  non-empty JSON value; different arguments or envelopes and missing/mismatched receipts remain
  fatal.
- Verification rule: reproduce the observation-to-permission handoff RED, add server/tool/argument
  substitution negatives, run the full receipt suite, and verify the installed app. Do not claim a
  live completed turn when an independent admission or schema gate stops execution first.

## 2026-08-26 — Desktop installation includes the managed API runtime

- Evidence: a correctly signed rebuilt desktop opened with a healthy IPC listener but its launcher
  exited because Finder startup sets `HSM_COMPANY_OS_SKIP_BUILD=1` and the expected managed
  `hsm_console` executable was absent. Copying only `Company OS.app` is therefore not a complete
  installation.
- Guardrail: use `scripts/install-company-os-desktop-app.sh` for local installations, provide both
  verified desktop and `hsm_console` binaries, and require its atomic runtime publication plus
  byte-for-byte comparison before reopening. A GUI window or IPC listener alone does not prove the
  managed backend started.

## 2026-08-27 — A harness plugin's defaults can silently override governed tools

- Evidence: `pi-fff@0.1.12` sat enabled in the omp plugin lock, undocumented in
  `tools/omp-extensions/README.md`. With no feature-state file present, ALL its features default
  on, and two of them register tools literally named `grep` and `read` — replacing the built-ins
  the governance extension and session policy were written against. Its read override fuzzy-resolves
  paths AFTER the `tool_call` admission event, so the admitted intent and the executed path could
  diverge; its peer-deps pulled a second, upstream `@mariozechner/pi-coding-agent@0.73.1` into the
  same process and even its fallback paths executed upstream's tools, not the fork's. Live frecency
  DBs proved the runtime had been indexing for weeks.
- Guardrail: a plugin lock lists what is installed, not what is running — audit registered TOOL
  NAMES against built-ins for every harness plugin, and treat "features default on when the config
  file is absent" as an override hazard (an absent file is not a neutral state). Overrides are
  disabled via `~/.omp/agent/extensions/pi-fff.json` (additive features only); deleting that file
  re-enables them silently.
- Verification rule: attribute observed tool-output shapes by grepping the actual installed bundles
  for the emitted strings before crediting a harness's built-in ("Use skip=" existed in NO installed
  package — the observation came from a different harness entirely). Behavior claims about "the
  built-in tool" must name which of the in-process copies serves the call.

## 2026-08-28 — Repository-scale continuity comes from committed objects, not larger windows

- Principle: enlarging a coding agent's context window is not the primary scaling lever. Context is
  transient working memory; completed work must become a committed, addressable object that later
  workers can inherit, resume from, and query without re-deriving it.
- Guardrail: before handoff, promote completed work into the appropriate durable objects—source
  commits, versioned task state, verification evidence, run artifacts, memory, and explicit
  dependency or remaining-work records. Use Company OS to bind and expose those objects; do not use
  chat history as the system of record.
- Verification rule: a handoff is resumable only when a later worker can reconstruct the completed
  state and next action from repository and Company OS references without replaying the prior
  worker's transcript.
## 2026-08-31 — Installed Company OS runtime can lag route source

- Evidence: the live `/workspace/radar` page returned `Outcome Radar unavailable (404)` while the repository `target/debug/hsm_console` contained the registered `outcome-radar` route and the installed `~/.company-os-desktop/runtime-target/debug/hsm_console` did not. Replacing the rebuildable managed runtime with the verified repository binary and restarting the owned API process made Radar return `1 proposals`; the company picker also switched between `Acme Launch Works` and `Gestion Velora Inc.` successfully.
- Guardrail: when a new Company OS route is present in source but unavailable in the desktop UI, fingerprint the actually running managed binary before changing proxy or database code. Runtime publication is part of the route verification contract.
- Verification: `node --test web/company-console/scripts/outcome-radar-surface.test.mjs`, `git diff --check`, and `bash scripts/agent-red-squigglies.sh` passed; the live browser check showed no Radar 404 and preserved the selected Gestion Velora company.

## 2026-08-31 — Eventual canonical shell is not the current usable desktop

- Evidence: the canonical-product ADR names GPUiX as the target customer renderer, but the checked-in GPUiX app still labels itself a feasibility build and exposes only Start, Outcome Radar, Runs, and Evidence. Launching it as “the Company OS desktop app” surprised the operator, who expected the substantially richer installed Zeron application. Its first screen also surfaced a raw API connection error while the Company OS stack was still starting.
- Guardrail: distinguish target architecture from current product maturity. When asked to open the Company OS desktop during the GPUiX migration, open the installed `Company OS.app`/Zeron experience unless the user explicitly asks to preview or test GPUiX. Never describe a migration feasibility shell as the mature desktop solely because an ADR calls it canonical.
- Verification rule: before presenting a desktop, identify the exact bundle/executable, confirm whether it is release-supported or a migration preview, wait for its required runtime health, and name that status truthfully to the operator.

## 2026-09-02 — Never hand off a stale temporary artifact path

- Evidence: the architecture deck was edited under `/private/tmp/claude-501/.../scratchpad/`; that temporary file was later cleaned up, and opening the previously reported path produced `ERR_FILE_NOT_FOUND`.
- Guardrail: before opening or handing off any local artifact, verify the exact path exists. Treat `/private/tmp` scratchpad paths as ephemeral; copy deliverables to a stable repository location before presenting them as openable.

## 2026-09-03 — Guard the monolithic root Rust test link

- Evidence: `cargo test --lib shared_packages` still builds and links the entire
  root Company OS unit-test harness before applying the name filter. On this
  machine the interrupted link left `./target` at 7.5 GiB, reduced free disk to
  about 7 GiB, and produced a 667 MiB test executable; the operator also
  observed host-wide resource pressure and a crash. A persistent heap leak is
  not established by this evidence—the unsafe operation is the oversized test
  link under constrained resources.
- Guardrail: run root tests only through `scripts/cargo-reliable.sh`. Every
  `test` gets one Cargo job, no incremental or debug artifacts, and the macOS
  low-memory linker wrapper. Every compiling command refuses below
  `HSM_CARGO_MIN_FREE_KIB` free (default 1.5 GiB) on the target volume, the
  checkout's volume, and `/`. The original 24 GiB pre-test refusal and its
  `HSM_CARGO_ALLOW_LOW_DISK_TEST` override were replaced on 2026-10-03
  (cc9bccf64).
- Verification (of the 2026-09-03 version): the shell syntax check passed; both a forced-risk probe and the
  real low-space `cargo test --lib --no-run` exited 78 before invoking Cargo;
  no target files were open, and `cargo clean` removed only 7.4 GiB of
  rebuildable `./target` artifacts. The full root test suite was not rerun.

## 2026-09-03 — Auto-migration-off startup must gate schema-dependent workers

- Evidence: `HSM_COMPANY_OS_AUTO_MIGRATE=0` left the durable native-worker
  cancel/reclaim columns absent while the reclaimer still started, producing a
  supervised `column run.reclaim_refusals does not exist` loop.
- Guardrail: startup probes migration-owned columns through
  `information_schema` before spawning the native reclaimer. If the schema is
  unavailable, skip that worker with one actionable migration/configuration
  warning; never probe a missing column inside the supervised loop. Provider
  presets likewise replace the complete worker provider order so stale env-file
  fallbacks cannot silently call other inference services.
- Verification: `cargo check --bin hsm_console`, `bash -n scripts/company-os-up.sh`,
  and `node --test scripts/company-os-supervision.test.mjs` passed. The exact
  launcher run remained blocked before binary startup because no local or Docker
  Postgres endpoint was available.

## 2026-09-03 — Model defaults are not Company OS product identity

- Evidence: the Bezalel comparison initially treated Bezalel as model-agnostic
  while under-weighting Company OS's provider-neutral runtime and external-adapter
  contracts. Company OS currently ships opinionated default provider/model settings,
  but its control-plane contract is intended to route governed work to approved
  models and agent runtimes.
- Guardrail: describe Company OS as a model-agnostic institutional control plane;
  distinguish model/provider defaults from the product boundary, and compare
  Bezalel's one-MCP portability against Company OS's model-neutral runtime plus
  organizational governance.
- Verification: `docs/company-os/COMPLETE_COMPANY_OS.md` and
  `docs/company-os/COMPANY_OS_GOVERNANCE_LEDGER_RUNTIME_AND_RESILIENCE.md` document
  the native provider-neutral runtime, multiple provider protocols, and external
  adapters; this clarification does not claim every optional provider lane is
  deployed or equally production-ready.

## 2026-09-07 — Product references must shape the working interaction

- Evidence: after the Company OS layout improvements, the operator asked to keep
  the layout while applying Grok/Vercel interaction logic, then supplied the
  xai-org Grok Build, prompts, and plugin marketplace repositories. The native
  Home still needed a working prompt and a way to resume existing conversations;
  the workflow view described opening a task without providing a link.
- Guardrail: treat these references as interaction requirements. Reuse the
  existing governed composer and persistent conversations, keep drafts scoped to
  their conversation, put results near the work title, and provide a working
  next action. Service discovery should show business uses and distinguish saved
  setup from an evidenced connection. Preserve the installed Zeron layout when
  the user asks to keep it.
- Verification: in `external/company-os-desktop`, run
  `RUSTC_WRAPPER= CARGO_PROFILE_DEV_DEBUG=0 cargo test -p zeron-ui --lib company:: --offline`
  and the composer, shell navigation, and workflow presentation test scopes;
  then exercise the installed app's drafts, recent conversations, task links,
  and connector catalog. A source build alone does not verify sign-in or a live
  governed run.
- Connector handoff evidence: the bundled execution service on 3849 answered MCP
  requests but returned a JSON 404 for the OAuth landing page. Treat account
  sign-in availability separately from execution/MCP health. Verify the browser
  destination, never infer authentication from tool or account counts, and do
  not forward company credentials in a public-page probe. The native
  `company_surfaces::executor_connect_tests` scope verifies missing setup and
  navigation-only responses through local public-RPC fixtures.

- Follow-up correction in the same session: the operator rejected the connected
  screens as insufficient Grok/Vercel UX. Navigation links alone did not resolve
  the mixed dark/light surfaces, nested composer cards, visible coding controls,
  repetitive metadata, or profiles opening directly into settings forms.
- Additional guardrail: adopt the reference through the actual composition and
  interaction hierarchy. Use the installed appearance consistently, put the
  request and ongoing work first, disclose configuration on demand, present an
  agent's purpose and recent work before its edit form, and keep the first
  connector action clear. Inspect the working desktop at normal and narrow
  widths before claiming that the design has improved; preserving functionality
  alone does not establish good UX.

## 2026-09-07 — Native Connect must reach provider approval

- Evidence: the operator rejected a Connect action that opened localhost
  Company Console to configure another service. The direct sign-in RPC now
  checks provider readiness, opens only the provider approval URL when ready,
  and keeps progress, cancellation, completion, and missing setup in Zeron.
  Live Gmail readiness was false, and Connect displayed native setup without
  opening a browser. Isolated fixtures exercised approval URL, callback, and
  explicit saved-account confirmation.
- Guardrail: account sign-in is a product flow, not an admin-page shortcut.
  Keep setup requirements separate from account authorization and checked
  service access. Show plain guidance first and disclose administrator details
  on demand. Never infer usable OAuth registration from an installed harness.
- Selection now reads readiness before presenting Connect. Set up sign-in and
  Check again remain read-only even when an administrator enables OAuth during
  the session. A separate public-RPC fixture verifies one authenticated GET
  with no session or approval URL for both configured and unconfigured hosts.
- Recovery evidence: Browse services showed a transient directory error while
  Refresh only reloaded saved services. Refresh now retries the visible
  directory query too; the read-only directory API returned HTTP 200 afterward.
- Verification: run `RUSTC_WRAPPER= CARGO_PROFILE_DEV_DEBUG=0 cargo test -p zeron-engine --lib --offline company_surfaces::`
  from `external/company-os-desktop`, then exercise native Services in the
  installed build. Real consent still requires the provider registration in
  `docs/company-os/DESKTOP_CONNECTOR_SIGN_IN.md`.


## 2026-09-07 — A connector ends at usable account tools

- Evidence: the operator rejected the native Services setup screen. Outlook
  was absent from the seeded desktop catalog, and direct OAuth stored an account
  that Executor-backed tools did not consume. A provider login and a tool-count
  badge were insufficient evidence of the requested connector experience.
- Guardrail: validate the entire chain: app discovery, provider approval,
  account identity, canonical credential broker, explicit account selection,
  admitted tool execution, health, and reconnect. Platform app registration is
  an installation responsibility; keep it out of the ordinary account flow.
- Keep company overrides ahead of platform defaults. A newer login must revoke
  older refresh claims, and refresh token/client reads must share the claimed
  version. Revalidate connector availability after external approval returns.
- Identity lookup proves identity. Record checked service access only after a
  data API read; document-specific APIs stay unverified until their first read.
  Treat per-document 404 separately from credential revocation.
- Provisioning follow-up: the operator explicitly asked why provider OAuth
  had not been configured. Local environment files contained no registrations,
  but the existing Chrome sessions had Google Cloud access and Gestion Velora
  Entra administrator access. Those sessions enabled creation of a dedicated
  Google project and a tenant-scoped Microsoft native application. After its
  registration was saved, Microsoft readiness passed and Zeron showed Connect.
  Inspect authorized provider consoles before treating absent local client
  settings as a user-only blocker. Carry setup through configuration and live
  verification; distinguish a registration, saved consent, and checked access.
  If automatic approval review blocks a concrete provider change, state the
  exact rejected audience/permission/API set, request that approval, and keep
  the prepared provider form available. Do not claim that pending setup ran.
- Verification: Company UI and CompanySurfaces fixtures, focused account-catalog
  and request-construction tests, then the installed app. The SQL provisioning
  and reconnect fixture uses isolated temporary tables with rollback; it does
  not establish production RLS/admission or live provider access. See
  `docs/company-os/DESKTOP_UX_VERIFICATION_2026-09-07.md` for exact evidence.

## 2026-09-07 — Connector setup belongs to the product operator

Repeated user correction: customers should click Connect, approve at the provider,
and see the account in Company OS. An OAuth button or environment template alone
is not completed provider setup. Keep registration details secondary and report
client registration, deployment, consent, and verified API reads separately.
Provider contracts differ: Slack uses bot installation responses, Notion uses
Basic-auth JSON with a version header and nullable refresh tokens, and modern
Stripe Connect returns an account binding that must accompany platform-key reads.
Verification: `python3 scripts/company-os-oauth-contract-tests.py`; desktop engine
`cargo test -p zeron-engine --lib --offline company_surfaces::connector_sign_in_tests::`.
See `docs/company-os/DESKTOP_CONNECTOR_SIGN_IN.md` for exact configuration and
uncompleted external registration steps.

## 2026-09-07 — Agent management starts with the job

User feedback on the long desktop settings form: make it easier to understand
what an agent does, manage its capabilities, and adapt it through conversation.
Lead the profile with responsibilities, assigned skills, supervision and recent
work. Offer conversational instruction proposals with editable current/proposed
review and an explicit Apply action. Keep proposals separate from saved settings;
skills and behavioral instructions do not grant account access or enforce approvals.
Verification: desktop `cargo test -p zeron-ui --offline company::` and
`cargo test -p zeron-engine --offline --lib agent_adaptation`; native walkthrough
must separately verify real proposal generation before claiming chat works.
Follow-up correction: adaptation should look like the existing Home chat. Reuse
its composer frame, inset send arrow, starter prompts and transcript styling;
avoid introducing a separate bordered form with explanatory paragraphs. Verify
the installed empty, typing and multiline states alongside the Home reference.

## 2026-09-07 — Form spacing and connection pages need the actual visual reference

- Evidence: the operator rejected text vertically centered inside tall fixed
  agent-blueprint fields after asking that it not sit against their top edges.
  They also rejected the flat green callback page and supplied a violet grain,
  halftone, charcoal-frame reference. Company OS should be the only visible brand,
  retaining the bold wordmark treatment instead of a secondary subtitle.
- Guardrail: address field-spacing feedback with comfortable padding and compact
  content-driven height before centering text in oversized multiline boxes.
  Use the supplied background reference's texture, palette, and composition;
  do not substitute an unrelated generic theme or embed its phone/chat screenshot.
  Keep approval received distinct from an account confirmed saved.
- Verification: build the desktop from `external/company-os-desktop`; inspect
  the installed blueprint's empty, short, wrapped, and overflowing states, then
  preview all callback outcomes at desktop and narrow widths. Report any checks
  that could not be completed instead of treating a build as visual verification.

## 2026-09-08 — Wallpaper previews must preserve the picture's composition

- Evidence: the Moonlit ride preview cropped out the rider and horse along the
  lower edge, while its caption overlapped the terminal lettering in the artwork.
- Guardrail: fit the complete image inside a proportional preview. Place the
  caption and sample controls outside the artwork; a shallow cover-cropped banner
  is unsuitable for judging which wallpaper to choose.
- Verification: build `company-os-desktop`, then inspect Settings → Appearance
  with Moonlit ride selected in the installed app. Confirm that the full subject
  is visible, labels do not overlap the picture, and the gallery remains scrollable.

## 2026-09-11 — Measure compaction as a window, not a summary

- **Trigger:** arXiv:2608.28444 (sliding window + sinks beats linear attention)
  mapped onto Company OS compaction; the LongMemEval replay bench was built to
  test it.
- **Root cause of two false starts:** (1) the bench first ran with the product
  retained-user-message budget (64k) under a 12k window, so compaction could
  never get under the threshold and summaries nested until the "compacted"
  context was 2.5x the full transcript; (2) the answer-word metric scanned the
  final context including the question itself, so every arm scored 1.0.
- **Preventive rule:** when scaling a context window for a bench, scale every
  budget that competes with it (retained messages, pinned sinks) by the same
  ratio; and score evidence survival on the history only, excluding the item
  that carries the query. A survival metric that reads 1.0 for every arm is
  measuring the query, not the memory.
- **Also learned:** the real LCM gate refuses 90–100% of compactions on
  marker-free chat (`not scoreable`), so plain conversation is never compacted
  in Company OS today; tagged metadata lines (`Handoff: …`) make windows
  scoreable.
- **Applied in:** `crates/hsm-compaction-window-bench/src/main.rs`,
  `docs/company-os/evidence/COMPACTION_WINDOW_BENCHMARK.md`.
- **Verification:** `./target/debug/hsm-compaction-window-bench --gate both`
  (500 questions, artifact `docs/company-os/evidence/runs/compaction_window_bench.json`).

## 2026-09-14 — A desktop window opens only after its managed API is healthy

- **Evidence:** the installed Company OS app rendered an `Offline` badge and a
  raw `127.0.0.1:3847` refresh error while its launcher was still starting; an
  update had also discarded the exact private-development migration allowlist,
  causing `hsm_console` to exit its provenance check.
- **Guardrail:** preserve an existing exact unpublished-migration authorization
  across app updates, keep auto-migration disabled, and gate native window
  creation on a successful `/api/company/health` response while retaining the
  launcher as the live supervisor. Never use launcher-process exit as readiness.
- **Verification:** cold-stop the repo-owned stack, open the installed app, prove
  API health returns 200, and inspect Workflows for live records with no offline
  badge or raw transport error.

## 2026-09-14 — Registry coverage drift must not disable provider runtime

- **Evidence:** one unregistered `company_os_*` inventory file caused the typed
  command runner to reject every provider-readiness operation, repeating raw
  registry diagnostics on each selectable Codex model card. A second script
  appeared during the rebuild and reproduced the outage immediately.
- **Guardrail:** explicit registry validation and CI still fail on inventory
  drift, but runtime dispatch ignores only additive count/unregistered-file
  coverage errors; all malformed policy, duplicate, stale, or missing-target
  errors remain blocking. Unknown readiness stays selectable and never renders
  backend stderr on a model card.
- **Verification:** reproduce additive drift against the runner, prove an
  already-registered readiness operation still dispatches, run the explicit
  registry validator separately, and inspect the installed model picker for
  green readiness without internal diagnostics.

## 2026-09-14 — Governed OMP reads inherit the signed workspace, not its private launch directory

- **Evidence:** run `204b7ea7-65cc-45d5-8e15-675003a59167` had a valid signed
  Company OS grant containing `company_os_health` and repository-read authority,
  yet OMP reported missing tools, failed relative reads, joined multiple search
  roots with semicolons, and requested approval for `pwd`. OMP was intentionally
  launched from a private directory to prevent environment autoloading; the
  broker and hook mistakenly treated that isolation directory as the workspace,
  and the grant omitted OMP's `bash` spelling.
- **Guardrail:** carry the one exact signed workspace root through broker launch
  and hook verification, resolve every relative OMP file target from that root,
  register the Company OS MCP bridge before provider startup, and include each
  adapter's real native tool spelling in the signed ceiling. A command already
  admitted by a read-only signed prefix is allowed directly and must not create
  a second approval card.
- **Verification:** keep hook regressions for relative read/search resolution,
  capability tests for `bash` + `pwd` direct allowance, and broker tests that
  assert `company_os_health`, the exact workspace root, and the native guard
  environment reach an isolated OMP launch.

## 2026-09-14 — Nested typed wrappers must reuse their parent command runner

- **Evidence:** provider launch receipt
  `7b64e0be-a087-43de-85ee-ec00c4dbe0c5` failed with status 78 after its
  provider-evidence child timed out. The broker had handed down the trusted
  prebuilt runner, but `company-os-provider-evidence-recorder` ignored it and
  invoked `cargo run` while its parent `cargo run` still held the same cache
  lock, creating a deterministic 30-second self-deadlock.
- **Guardrail:** every compatibility wrapper that can run below another typed
  command must use `company-os-command-bootstrap.sh` and honor a regular,
  non-symlink runner only from the wrapper-owned command cache. Standalone and
  Finder launches may fall back to Cargo; nested launches must not re-enter it.
- **Verification:** run the evidence-recorder test with a handed-down fake
  runner and a fail-fast fake Cargo, then run the shared bootstrap contract,
  command-runner crate tests, and the complete provider-broker suite.

## 2026-09-15 — A "remediation completed" claim needs the runner that makes its test green, and the suite that runs it

- **Evidence:** the platform-grade review recorded the first-run UI-only gate
  as complete. Its test (`web/company-console/scripts/first-run-execution.test.mjs`)
  passed 6/6 only under `--experimental-strip-types`, failed under plain
  `node --test` with `ERR_UNKNOWN_FILE_EXTENSION`, and was absent from the
  Console `npm test` script, so no gate would have caught a regression.
- **Guardrail:** when a review or task note claims a test proves a change,
  record the exact command that ran it and confirm the test is reachable from
  the suite the release gate executes. A test that only passes by hand is
  evidence of one run, not coverage.
- **Verification:** `grep -c first-run-execution web/company-console/package.json`
  returns 1 and `npm --prefix web/company-console test` reaches it.

## 2026-09-15 — Never run whole-file rustfmt on a shared, dirty file

- **Evidence:** fixing AG-1 touched one hunk each in `src/company_os/http_worker.rs`
  and `src/company_os/external_adapter.rs`; the working diff showed 9 and 4
  hunks and HEAD was not rustfmt-clean, so whole-file `rustfmt` looked like it
  had churned other sessions' lines. `git diff -w` proved the extra hunks were
  those sessions' substantive uncommitted edits, not formatting; the risk was
  real even though this time nothing was reformatted.
- **Guardrail:** on a shared tree, run `rustfmt --check` on `git show HEAD:<file>`
  first. If HEAD is not clean, hand-format only the lines you changed (or
  format a scratch copy and copy back just your hunk); never reformat the file.
- **Verification:** `git diff -w -U0 -- <file> | grep -c '^@@'` should equal the
  number of hunks you intended to change.

## 2026-09-15 — Ledger "drift" measured from psql is a session-timezone artifact

- **Evidence:** every sampled `company_memory_entries_stored` row looked drifted
  from its `company_memory_entry_events` baseline (300/300), differing only in
  `created_at`/`updated_at`; the psql session ran in `America/Toronto` and
  `to_jsonb(timestamptz)` renders in the session zone, while the runtime pools
  (sqlx) connect in UTC. Under `SET TimeZone='UTC'` the same sample drifted 0/2000
  and the 365 non-snapshot rows drifted 0/365.
- **Guardrail:** before reporting projection drift, or running any DELETE/UPDATE
  that the row triggers ledger, pin `SET LOCAL TimeZone = 'UTC'` (or the runtime
  pool's zone) in that session. A one-off maintenance tool should be a sqlx bin
  like `src/bin/hsm_dream_snapshot_dedupe.rs`, not an interactive psql session.
- **Verification:** `psql ... -Atc "SET TimeZone='UTC'; WITH s AS (SELECT * FROM
  company_memory_entries_stored ORDER BY random() LIMIT 200) SELECT count(*)
  FILTER (WHERE e.snapshot IS DISTINCT FROM to_jsonb(s.*)) FROM s LEFT JOIN LATERAL
  (SELECT snapshot FROM company_memory_entry_events e WHERE e.memory_id=s.id
  ORDER BY aggregate_version DESC LIMIT 1) e ON true"` returns 0.

## 2026-09-15 — Per-tick writers need an idempotency check against what the sink stores

- **Evidence:** `dream_routing_tick` appended a memory row and a governance event
  on every automation tick since 2026-05-24: 182,110 snapshot rows for 337
  distinct bodies (99.8% of company memory) and 335k governance events (81% of
  the ledger). The arbitrator's exact-duplicate merge (2026-08-04) stopped the
  memory growth but the governance event was still written per tick, ~10k/day
  with 17 console processes ticking the shared database.
- **Guardrail:** a periodic writer checks for an existing row before writing,
  compares against the canonical stored form (`memory_arbitrator::canonical_memory_body`,
  not the raw payload), serializes its body deterministically (sort ties), and
  skips every side effect, including receipts, when the primary write is refused.
- **Verification:** `DATABASE_URL=postgres://hsm:hsm@127.0.0.1:5432/hsm_company_os
  bash scripts/cargo-reliable.sh test --lib -- intelligence_operator::tests` leaves
  one memory row and one governance event after three unchanged ticks.

## 2026-09-26 — Read-only governance needs a nonlocking delegation capability

- **Evidence:** the authenticated blob-artifact index returned HTTP 500 because
  `hsm_company_readonly` could not execute `company_active_delegation(UUID,TEXT,TEXT,BOOLEAN)`.
  A fresh isolated database now grants a fixed nonlocking wrapper to the read-only
  and runtime roles; the rebuilt API returned HTTP 200 and read both child bundles
  with matching digests.
- **Guardrail:** when a read-only route uses governance preflight, check function
  privileges under its actual pool role. Keep the boolean locking authority
  function exclusive to the runtime role, and grant a tenant-checked wrapper
  that always passes `false` to read-only callers. Mutation preflight shares this
  nonlocking path, so the runtime role needs the wrapper too.
- **Verification:** on a migrated scratch database, check
  `has_function_privilege('hsm_company_readonly',
  'public.company_active_delegation_read(uuid,text,text)','EXECUTE')` is true
  and the same check for `company_active_delegation(uuid,text,text,boolean)` is
  false; then read an authenticated blob index through the read-only API lane.

## 2026-09-27 — Own the Jevgrep-like Company OS workflow

- **Evidence:** the user wants a grep-style CLI owned by Company OS, with
  agent instructions in its structured output and a built-in skill that teaches
  when and how to use it. Our `scripts/agent-research.mjs` already emits
  `instructions`, ranked source leads, citations, and an end marker; an
  upstream `jg` integration was the wrong interpretation. The local five-case
  lexical retrieval fixture found the expected paths 5/5 times, which does
  not establish agent task success or token savings.
- **Guardrail:** lead with our CLI and its `skills/agent-research/SKILL.md`.
  Show a command, actual packet fields, and the agent's next verification step.
  Treat external retrieval projects as reference material, not product
  dependencies, unless the user explicitly requests their integration.
- **Verification:** run `node scripts/agent-research.mjs "How are source
  declarations extracted in agent-research-symbols.mjs?" --root . --backend
  rg --include scripts/lib/agent-research-symbols.mjs --limit 3` and inspect
  its instructions, cited results, and end marker.

## 2026-09-27 — Keep Jevgrep's workflow separate from OpenJev experiments

- **Evidence:** OpenJev is an independent local model, not TypeSafe's Jev or
  Jevgrep. The five-case local guided comparison found expected paths in 4/5
  cases at 32.8 seconds median, versus 5/5 at 0.68 seconds for the lexical
  path. No paired agent-answer result supports choosing OpenJev for agents.
- **Guardrail:** expose our own research CLI and skill as the agent workflow.
  Keep the OpenJev judge behind operator enablement and the HTTP experiment
  interface; never describe its results as Jevgrep results.
- **Verification:** inspect the `workspace_colgrep` tool schema for the normal
  research action and confirm the OpenJev option remains explicitly gated in
  `src/company_os/colgrep_bridge.rs`.

## 2026-09-27 — Show answer outcomes and token cost for agent research

- **Evidence:** the initial three-task protocol gave bounded `rg` 0/3 with
  15,889 input tokens and our compact-skill CLI 1/3 with 27,967. Its declaration
  question was ambiguous and agents had no reserved final-answer turn. In the
  corrected protocol v2, both surfaced relevant source in 3/3 tasks; bounded
  `rg` answered 0/3 with 18,431 input tokens and our CLI answered 2/3 with
  36,135. The initial v2 scorer falsely marked the correct “omits ... local”
  answer wrong; saved answers were reviewed and rescored without rerunning the
  model. See
  `docs/company-os/evidence/runs/agent_research_agent_eval_protocol_v2_20260927/`.
- **Guardrail:** show task answers, actual tokenizer counts, and failures next
  to retrieval recall. Say explicitly when one metric improves while another
  worsens. Keep the entry skill short and move advanced options to a reference;
  test any broader routing or token-saving claim on a representative Company OS
  quality pack before promoting it.
- **Verification:** run `python3 -m unittest scripts/test_agent_research_agent_eval.py`
  for the rubric regression; inspect saved answers against source and use the
  reviewed summary, because regex checks can miss correct answers or accept
  hallucinations. For new evidence, rerun the v2 protocol with the same local
  model and a new evidence directory.

## 2026-09-27 — Do not confuse a shorter research packet with a better agent

- **Evidence:** a four-condition local ablation found 2/3 complete answers for
  the full CLI packet plus skill and 0/3 after answer review for either short
  packet condition. The short packet with skill used 47,545 input tokens versus
  47,896 for the full packet because it made more tool calls. A filename-ranking
  tweak also reduced the five-case retrieval fixture from 5/5 to 3/5 and was
  reverted. The failed packet variant was removed from the product CLI. See
  `docs/company-os/evidence/runs/agent_research_packet_ablation_20260927/`.
- **Guardrail:** compare final answers and tool trajectories before promoting a
  smaller agent packet. Review regex passes for missing requested facts. Keep
  the full packet and describe the skill as a usage guide until a same-packet
  skill ablation on representative tasks establishes its contribution.
- **Verification:** run `node scripts/agent-research-eval.mjs --root . --backend rg
  --gate` and review the saved ablation answers beside
  `reviewed-summary.json`; do not use raw regex passes as the final verdict.

## 2026-09-28 — Put opened evidence beside its control

- **Evidence:** in Robinhood Trenches, Open token trail fetched and rendered a
  valid result, but placed it after a long Wallet Trails ranking table. The
  operator could not tell whether the click worked.
- **Guardrail:** put on-demand detail before a long source list, and bring it
  into view when opened from a row. Keep loading, errors and evidence in the
  same place.
- **Verification:** `CHROME_EXECUTABLE='/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' node website-clones/robinhoodtrenches-clone/tests/token-trail-browser.test.mjs`
  checks result order and visibility after opening the last ranking row.

## 2026-10-02 — Company identity opens Home; models belong in chat

- **Evidence:** the desktop's Model chat link inherited the Company OS work
  draft and hid the OMP/Codex/Claude picker. A background Console session
  refresh also replaced a working desktop company with a binding that returned
  401 on the desktop principal-session route.
- **Guardrail:** admit a verified company to Home without waiting for model or
  proof setup. Open Model chat with provider choices visible immediately. A
  browser refresh may renew only the same verified desktop company; a switch
  must verify the exact desktop principal binding before replacing it.
- **Verification:** build the desktop, inspect Home → Model chat → model picker
  in the installed app, then reload the Console and confirm the active desktop
  company remains the same.

## 2026-10-03 — Check browser Origin against the public console host

- **Evidence:** a Gestion Velora CLI grant submitted from `127.0.0.1:3050`
  returned `S-REQ-INVALID/cross_origin` before reaching the host. An invalid,
  grant-free POST with that same Origin reproduced 403; after using the forwarded
  host and protocol, it reached payload validation and returned 400
  `invalid_request`. A different Origin still returned 403.
- **Guardrail:** on Console routes behind a proxy, compare browser Origin with
  the externally visible forwarded host and protocol, as the human-session
  routes do. `req.nextUrl.origin` may name the internal Next server.
- **Verification:** POST an invalid JSON body to `/api/cli-auth/authorize`
  with the public console Origin and expect `invalid_request`; repeat with a
  different Origin and expect `cross_origin`.

## 2026-10-03 — Bare Company OS in Tern opens OMP

- **Evidence:** the user clarified that bare `companyos` should open an OMP-style
  terminal chat for Gestion Velora. The installed command had opened Zeron.
  After changing that machine-local default, Tern launched OMP, called the
  CLI-bound `mcp__company_os_get_company` tool, and displayed “Gestion Velora
  Inc.”
- **Guardrail:** check the resolved installed command as well as the source
  launcher. Verify the selected company through the host before opening OMP;
  keep desktop available through the explicit `companyos desktop` command.
  Describe this OMP profile as read-only Company OS access until governed run
  receipts are implemented for its turns.
- **Verification:** launch bare `companyos` in Tern and ask for the active
  company through the connected tool; expect the host's display name.

## 2026-10-03 — Harness choices must match host admission

- **Evidence:** the desktop picker could fall back to every catalog descriptor
  when none was enabled, including uninstalled or unbrokered agents, and could
  reinsert a disabled harness from an existing chat. A local model preview could
  also appear selectable before the host catalog replied.
- **Guardrail:** offer only installed, enabled Company OS broker adapters;
  confirm the selected model with the host and recheck harness availability at
  run dispatch. Keep model providers such as OpenRouter inside the executing
  harness's model list. Keep Pi Durable and Hermes out of the production picker
  until each has its own governed adapter and receipt path.
- **Verification:** in `external/company-os-desktop`, run the focused
  `offered_harnesses_follow_the_catalog_enabled_flags` UI test and
  `production_run_resolution_checks_enablement_and_broker_identity` engine
  test, then open the desktop picker against a host with Pi and OMP installed.

## 2026-10-03 — Prove terminal replies against the host ledger

- **Evidence:** an installed governed OMP turn called `company_os_health` and
  produced host `run_capability_action_allowed` and `run_capability_action_settled`
  receipts for one run, while its `execution-events` stream remained empty.
  Zeron later reported HTTP 401 during that run's settlement. A separate
  consequence probe produced a denied action and pending approval receipt, but
  the terminal surfaced a follow-up status error.
- **Guardrail:** treat model output, local MCP audit, and a run row as separate
  evidence. Claim turn completion only after the exact run has a host turn
  receipt; inspect the host governance ledger for each tool authorization and
  settlement. A terminal client must surface receipt failure explicitly.
- **Verification:** run one installed `companyos chat` read turn, then inspect
  its exact run's governance events and `execution-events`; attempt one
  consequential action and confirm a host refusal with no effect.

## 2026-10-04 — Preserve the parent binding in OMP MCP sidecars

- **Evidence:** governed terminal receipts showed the OMP TUI and MCP startup
  failing with exit 78. The TUI registers its Company OS MCP sidecar with the
  same `terminal_selected` model binding as its host-admitted run, but the MCP
  broker path classified every `mcp` invocation as Zeron-selected.
- **Guardrail:** validate the binding authority by its declared source for an
  OMP TUI's MCP sidecar; transport mode alone does not change the parent run's
  model-selection authority. Keep non-terminal MCP launches bound to Zeron.
- **Verification:** `bash -n scripts/provider-broker-implementation` and
  `git diff --check -- scripts/provider-broker-implementation` pass. The
  provider broker test suite was not run in this session.

## 2026-10-04 — Verify installed vendor contracts before calling integration blocked

- **Evidence:** the initial OMP/Tern plan called the TSP SDK unavailable, but
  `docs.stencil.so/tern/` publishes the protocol, `tern plugin types` emits the
  installed Luau signatures, and OMP 18.6.0 emitted native TSP frames in a
  disposable Tern pane. Public OMP source already contains the frame backend.
- **Guardrail:** check the installed tool, its generated types, public reference,
  and a bounded live probe before declaring a vendor integration blocked or
  inventing a second renderer.
- **Verification:** `tern plugin types /private/tmp/tern-sdk-probe`,
  `omp --version`, and `tern capture BLOCK --surfaces`; OMP's
  `PI_TUI_TSP_RECORD` captures frame verbs for the live probe.

## 2026-10-07 — A bare "error sending request for url" is two server defects, not one client blip

- **Evidence:** the desktop showed `harness protocol error: Company OS run
  admission failed: error sending request for url (http://127.0.0.1:3847/.../agent-runs)`.
  The same raw error was logged on 2026-09-01 as a launch race (UI up ~10 s
  before the launcher restored `hsm_console`) and left unfixed. A standalone
  axum 0.7.9 / reqwest 0.12.28 probe reproduces the exact text two ways: a
  handler panic (hyper drops the socket) and a port nobody is listening on.
  `hsm_console` bound its port only after pools, migrations and worker
  startup, and the console stack had no panic catcher.
- **Guardrail:** bind the console listener before slow startup so early
  connections queue in the kernel backlog, and keep `CatchPanicLayer` in
  `compose_console` so a panic is an HTTP 500 (`code=handler_panicked`), never
  a dropped connection. The same bare text also covers the desktop's 8 s
  client timeout ("operation timed out" in the chain); since `verify()` already
  waits out startup, a slow admission is the likeliest live cause. The desktop
  (`external/company-os-desktop`, `crates/harness/src/admission_retry.rs`) now
  resends the identical idempotent admission after a health probe and prints
  the error source chain by walking `source()`. On a raw `reqwest::Error`,
  `{e:#}` prints only "error sending request for url (...)".
- **Verification:** `bash scripts/cargo-reliable.sh check --bin hsm_console --lib`
  passes. `console::handler_panic_tests` is the regression test, but in the
  15 GiB cloud container both `cargo test --lib` and `cargo check --lib --tests`
  were SIGKILLed on the root crate, so it has not compiled or run there yet. The
  standalone probe showed the transport error without the layer and HTTP 500
  with it, and a request sent before `serve` started got 200 once serving began.

## 2026-10-13 — ADD COLUMN on a whole-row-snapshot ledger table needs a rebase in the same change

- **Evidence:** `20260927010000` added `embedding_space`, `embedding_surface`
  and `embedding_source_digest` to `company_memory_entries_stored`, whose
  ledger stores `to_jsonb(row)` snapshots. On the operating database all 707
  live rows (30 companies, last events 2026-08-14..09-22) then differed from
  their last event by exactly those three NULL keys, and in a rolled-back
  transaction an UPDATE and a DELETE of such a row both failed with "memory
  entry projection drift: event version 1". The Postgres log since 09-18
  showed no runtime hit yet, so it was latent. This is the third occurrence,
  after companies (`20260823030000` → `20260904080000`) and runs
  (`20260901020000` → `20260905020000`). Fixed by
  `20261013120000__memory_entry_ledger_rebase_after_embedding_identity_columns.sql`.
- **Guardrail:** a migration that adds, drops or retypes a column on a
  ledgered projection (`companies`, `agent_runs_stored`,
  `company_memory_entries_stored`, `memory_edges`, or any table with a
  `*_append_transition` trigger) must append rebase events in the same
  migration, scoped to the drift that column caused, followed by a fail-closed
  guard. Empty test databases never exercise this path, so the test must seed
  rows before the column change: `tests/memory_entry_ledger_embedding_rebase.rs`
  stages the migration chain to do that. Probe the live DB as
  `hsm_company_migration_owner` (the read-only and app roles hit RLS), with
  `TimeZone=UTC`.
- **Verification:** under `SET ROLE hsm_company_migration_owner; SET
  TimeZone='UTC'`, `SELECT count(*) FILTER (WHERE d.has_drift) FROM companies c
  CROSS JOIN LATERAL company_memory_entry_projection_drift(c.id) d` returns 0.

# Video Studio tool integration (2026-10-08)

- User correction: EffectCraft belongs embedded in the Company OS panel; an external link and handoff did not satisfy the request. When integrating an editor, inspect its web distribution and iframe support before settling for links. This implementation pins and checksum-verifies EffectCraft 0.4.0 and serves it under the console's vendor path. Verify with `npm --prefix web/company-console run test:openvid` and load the editor from `/workspace/openvid` in an authenticated browser.

## 2026-10-08 — Browser script names do not establish installed software

The user corrected an assertion that `evmAsk.js` and wallet extension frames proved Phantom or MetaMask were installed on this PC. The captured log establishes script provenance within that captured browser context, not the machine’s installed extensions. Keep the injector/source unverified until inspected in the relevant browser; distinguish this from the independently reproduced EffectCraft WebGPU device-loss failure. Verify with the affected browser’s source URL and extension inventory, not filename inference.

## 2026-10-09 — Verify the human owner session on desktop reopen

- Evidence: the owner's authorized development device appeared stuck in first run because principal-exchange discovery required UPDATE privileges on protected authority tables. A company-agent credential made company records visible, but did not establish the human owner's session.
- Guardrail: restore the existing human owner through signed device renewal, preserving the restricted runtime role and protected issuer validation. Verify the saved principal's human membership and owner role, then reopen the installed desktop. Company visibility or a company-agent principal alone is insufficient evidence.
- Verification: the principal-exchange runtime-role regression in `src/company_os/human_access/mod.rs`, followed by an installed desktop reopen and the matching `human_device_principal_exchanged` governance receipt.

## 2026-10-18 — Match the selected skin before recreating an app's appearance

- Evidence: the user requested a Spotifast-controlled Tern mini player, then clarified that it must match their selected skin. A generic charcoal Winamp treatment missed their orange `chobits-chiii.wsz` selection.
- Guardrail: when matching an existing app appearance, inspect its selected theme/skin setting and visible player first; reuse the selected local artwork and sprites where supported. Preserve the app's settings and keep third-party skin assets local.
- Follow-up evidence: repeated corrections and the final reference established controls, artwork and playlist stacked edge to edge in one rectangle in the right sidebar. Treat the supplied visual as the arrangement specification; do not infer pane docking or remove artwork from an ambiguous word such as “horizontal.” Verify both the content stack and its workspace placement in a full-window screenshot.
- Sizing evidence: the joined stack still left most of the sidebar empty because of a fixed 1×/2× cap. When the user asks for a sidebar player to use the space, fill its content area and let the queue scroll; check width and height coverage both before and after resizing, along with sprite hit targets.
- Verification: `python3 integrations/tern-spotifast/sync_skin.py` imports the selected archive; `python3 -B integrations/tern-spotifast/test_player.py` exercises the native Tern integration, including live queue reads and selection. Compare the rendered pane to the actual Spotifast mini player as well as checking command behavior.

## 2026-10-18 — Queue selection must preserve the playing context

- Evidence: selecting an upcoming song through Spotifast `play-uri` replaced its playlist with a single-track context; repeat-context then produced a list of the same song. A native Tern regression reproduced the lost following songs.
- Guardrail: a queue-row click must consume the existing queue to the chosen occurrence, matching Spotifast's documented picker behavior. Validate live queue identity and occurrence inside the owning app, preserve later rows during native confirmation, and stop on a failed command. Do not substitute standalone playback or deduplicate legitimate repeated queue entries.
- Verification: `python3 integrations/tern-spotifast/test_player.py` checks selection followed by another selection, unchanged playlist context, remaining songs, repeated occurrences, a shifted saved queue and a failed skip.
- Follow-up evidence: the user reported queue clicks that did not reach the chosen song. Native regressions reproduced acknowledged-but-unapplied skips, extra skips when playback was ahead of the saved file, and optimistic labels being mistaken for actual playback. A CLI acknowledgment is receipt only: serialize transitions, match live metadata and playback progress, reconcile the initial cursor, and use a shortened matching queue suffix for identical occurrences. Stop with visible feedback when confirmation fails. Those isolated fake-player tests established that asynchronous boundary, but the repeated real report showed that the saved-file approach still did not satisfy the actual picker. The native bridge below replaces the file and metadata heuristics.

## 2026-10-18 — A stale-file guard is not a working song picker

- Evidence: after the skip-pacing fix, the user again reported unclickable or wrong songs. The real pane showed every saved row disabled by its two-minute age; a native Tern regression also showed a completely different live queue while the plugin kept displaying saved songs. The old tests treated disabling old rows as success, which did not establish the requested selection behavior.
- Guardrail: when an embedded control must select a specific item, obtain identity and occurrence from the owning app's live API. Extend its local control interface when needed instead of refining index-counted commands over persisted snapshots. Verify old session files, no session saves, paused zero-position playback and duplicates. Confirm an actual installed-app selection before declaring the integration fixed; fake CLI tests alone establish protocol behavior.
- Installed-app evidence: the first native bridge passed 17 focused tests, but a real fifth-row click timed out. Spotifast displayed Spotify's Web API queue while local Next used librespot's own order; matching the current URI did not establish matching upcoming rows. Queue display, row validation and advancement must use the same playback owner's queue. For local playback, consume engine `SetQueue` events and require the bridge to identify its source; test disagreement between Web and engine order explicitly. A live failure overrides a green fixture suite.
- Restart evidence: the native CLI legitimately returns the single word `stopped` before loading a track. Treat that as a connected idle app so song and playlist choices remain usable; do not classify it as malformed track data or invent a current song.
- Cold-playlist evidence: starting Discover Weekly inside Tern produced the live engine queue but no selectable rows while Web catalog requests repeatedly hit Spotify's shared rate limit. Opening that playlist in native Spotifast populated its metadata cache immediately; real row-five and row-one selections then passed with exact URI, context and following-row verification. A warm native cache can hide a broken embedded flow. Resolve local queue labels through the existing authenticated session, preserve engine occurrence order, and verify a fresh playlist without native navigation.
- Verification: `python3 -B integrations/tern-spotifast/test_player.py` includes the expired-file and different-live-queue regressions; the native bridge patch adds authoritative queue snapshots and confirmed occurrence-aware selection, bounded by the app's private transport.

## 2026-10-18 — Embedded selection needs an in-pane return path

- Evidence: the user asked to choose playlists directly in Tern after an empty-queue button merely opened Spotifast. The internal picker now browses saved playlists, accepts names/links and starts a playlist context while retaining Back to queue. Browsing alone must not open another app or start playback.
- Guardrail: make the selection flow part of the integrated pane. Prefer account-matched local metadata. Public playlist-title requests require explicit opt-in; this user approved them after automatic approval review initially blocked disclosure of saved playlist links. Keep opt-in and cached names outside Git.
- Runtime evidence: a cold Python helper import wrote bytecode in the linked plugin source and Tern hot-reloaded, closing the picker. The same native regression passed with Python `-B` and failed without it in a disposable plugin copy. Run runtime helpers without source writes, and put mutable caches in `tern.plugin.data`.
- Verification: `python3 -B integrations/tern-spotifast/test_player.py` checks direct playlist selection, saved-name precedence, Unicode typing, links, empty queues, large-library scrolling and failed starts. Library/title helper tests use local fixtures and injected lookups; native test windows explicitly disable external title requests.

## 2026-11-01 — Message actions belong below the message

- Evidence: the user rejected copy and revert controls beside the prompt and copy at the top of a reply, and supplied an example showing an unboxed icon beneath the message.
- Guardrail: in Hearth, place sent-message actions below the bubble and reply actions below the reply; confirm hover and keyboard access in a real browser rather than treating presence in the accessibility tree as visual verification.
- Verification: `web/console/e2e/message-actions-fixture.mjs` checks the action positions and visibility in a built-console fixture.

## 2026-11-04 — Format email drafts and use the real signature

- Evidence: the user flagged a Gestion Velora draft whose paragraphs and signature were not presented as in their real emails.
- Guardrail: format email drafts with readable paragraphs and lists, and use the sender's actual configured email signature at the bottom. Verify it from the mail application or an appropriate existing sent message; do not substitute a shortened invented signature. If the available drafting tool cannot preserve formatting or insert the genuine signature, tell the user outside the client-facing message that those items remain to be completed before sending.
- Verification: inspect the saved draft in the mail application for formatting and the complete signature before reporting those as done.

## 2026-11-04 — Attach the promised document to email drafts

- Evidence: the user expected the Salami rental-management proposal to include the contract instead of promising it later; the first draft omitted it.
- Guardrail: when a draft offers a contract or refers to a document the recipient needs, prepare or locate the appropriate document and attach it to the same draft. Adapt templates to the recipient and remove other clients' information. Make the email text match the attachment, and confirm the attachment is present before reporting the draft ready or sending. If the document cannot be prepared or verified, say what is missing instead of implying it was attached.
- Verification: inspect the saved draft's attachment list and check the document's recipient, content, and confidentiality before sending.

## 2026-11-06 — An agent interface must run an agent

- Evidence: the user rejected a keyword-routed research demo presented after requesting a conversational, tool-using agent. A subsequent local model test called the real market tool but invented a number in its written summary.
- Guardrail: distinguish a guided demo from an agent, verify the actual model → tool → result flow in the user-facing interface, and do not present unverified generated numbers as sourced market evidence. State remaining capability limits plainly.
- Verification: `node web/market-desk/tests/local-research-agent.test.mjs` and `node web/market-desk/tests/local-research-workspace.test.mjs`; check a live question in the browser.

## 2026-11-06 — Follow the requested product, not a substitute demo

- Evidence: the user repeatedly supplied a chat-first research interface and fine-grained visual references. Earlier iterations substituted dashboard tabs, generic cards, and finally a conceptual flowchart, leaving the requested evidence-rich interaction and visual quality unfinished.
- Guardrail: implement the user's stated interaction, visual hierarchy, data flow, and named capabilities. Do not replace them with an easier demo, generic diagram, mock data, or a superficially similar feature, or present a partial slice as the requested result. When a requirement cannot be met, state precisely what is missing and keep working on independent requirements. Use the user's references as acceptance criteria, and inspect the real user-facing flow before reporting completion.
- Verification: exercise the requested conversation in the actual browser with real available evidence, compare the resulting cards to the supplied references, and state exactly which requested behaviors remain unverified or unavailable.
- Follow-up evidence (2026-11-13): the user selected the Research desk layout, then asked for OMP and Zeron's overall UI, UX, and visuals. Use their compact session chrome, grouped activity, restrained surfaces, and inspectable output as the visual reference for this research chat. Verify the actual client, including interactive evidence mounts and mobile navigation, with `node web/market-desk/tests/research-desk-browser.test.mjs`.

## 2026-11-30 — Keep a new mutation route's lock and revalidation where the auth inventory can see them

- Evidence: the first web search gateway handler delegated to a `&PgPool` helper that called a private `admit_search_tx`. `scripts/company-os-mutation-auth-inventory.mjs` then reported the route as taking no authority lock and not revalidating, and counted `admit_search_tx` as an undiscovered locking helper. The inventory follows handler delegates only through functions whose parameters include `Transaction<…>` or `ConsoleState`, and any other function that calls `lock_mutation_authority_tx` must be listed in `REVIEWED_LOCKING_HELPER_SITES`.
- Guardrail: for a new handler-owned mutation route, put `lock_mutation_authority_tx` and `revalidate_mutation_admission_tx` in the handler body (as `blob_artifacts::post_blob_store` does) or in a reviewed helper registered in the inventory. Pass test doubles through a `#[cfg(test)]` task-local rather than by splitting the handler behind a pool-taking function.
- Verification: `node scripts/company-os-mutation-auth-inventory.mjs` shows no new `classification_errors` entry and no new `undiscovered_locking_helpers` entry for the route; `node scripts/company-os-mutation-receipt-coverage.mjs` names the route's receipt path.
