# Lessons Ledger

Track repeated mistakes and the guardrails that prevent them.

## Entry Template

- **Date:**
- **Trigger (user correction or failure):**
- **Root cause:**
- **Preventive rule:**
- **Applied in files/areas:**
- **Verification that rule worked:**

## Active Rules

- Verify before claiming completion: tests/logs/evidence first, summary second.
- For non-trivial tasks, define a checkable plan before implementation.
- If implementation diverges or fails, stop and re-plan instead of pushing through.
- Prefer elegant, minimal changes over patch accumulation.
- For bug reports, execute fix workflow autonomously with concrete runtime evidence.
- For localhost AgentChat worker failures, verify the live provider/model first; if OpenRouter is unavailable and Ollama has an installed chat model, make local dev Ollama-first and prove with `agent-chat-endpoint-check.sh`.
- Treat `integrations.sh` as the integration catalog; use `executor.sh` as the way to call or execute catalog entries. Company OS equivalents: `company_integration_discover` (catalog) and `company_integration_import` / `POST /api/integrations-discovery/import` (executor lane).

## Latest Entry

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
