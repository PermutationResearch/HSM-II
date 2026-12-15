# Lessons Ledger

Track repeated mistakes and the guardrails that prevent them.

## 2026-11-29: Verify the referenced composer states

- The Research composer first used colored backplates behind textarea text. The owner then supplied screenshots showing logo-bearing atomic tokens, yellow topic highlights, a company context panel and a comparison table; the earlier implementation did not cover those states.
- For this composer, verify company, topic and comparison states against the supplied references before calling the visual work complete. Keep the existing chat transport, but use the isolated Token Input editor for actual inline pills. Missing events, consensus and slides stay explicitly unavailable rather than borrowing sample figures.
- The owner then required coverage of every Research capability. Derive composer capabilities from the live tool registry, source manifests and public saved-object catalogs; branding examples must never become a supported-capability allowlist. Verify a newly registered tool/source, a company outside the examples, exact markets, saved objects and current-thread documents, and carry canonical selected references to the harness without changing the original authorization question.
- The universal preview then exposed tool forms, identifiers and raw fields as its main view; the owner asked for easy-to-understand visuals. Keep broad capability support behind a simple preview: useful figures, visual comparisons and short excerpts first. Parameters and evidence details are optional, and missing data must not produce grids of empty cards. Verify the collapsed default as well as the advanced controls at desktop and mobile widths with `node web/market-desk/tests/composer-universal-browser.test.mjs`.
- The owner then rejected static sample galleries and basic sparklines. Verify real retained source histories with labelled time/value axes, precise hover and keyboard values, and useful period/scale controls. Plot full bounded UI projections rather than model digests. A live Polymarket receipt omitted `kind`; identifying its exact history tool prevented showing `0.086` without its correct `8.6¢` unit. Keep that source-shape regression in `composer-visual.test.mjs` and verify price, funding interval and cents semantics separately.
- The owner clarified that the same treatment must cover all Research features, including sent answers. Inventory the actual registered capabilities, reuse the shared graph for timestamped answer results, and give every retained payload a structured table/record/document/status fallback. Share the projection between the host and client rather than maintaining separate inference rules. Representative family tests do not prove every provider payload was exercised; report them separately from the complete catalog inventory. Keep incompatible units in separate views and retain existing action controls.
- Verification: `npm --prefix web/research/ui run build:composer`, `node web/market-desk/tests/token-composer-browser.test.mjs`, and `node --test web/market-desk/tests/composer-context.test.mjs`. Browser fixtures identify their figures as test data; the host tests retain price evidence and reject missing or zero prices.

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

- For localhost AgentChat worker failures, verify the live provider/model first; if OpenRouter is unavailable and Ollama has an installed chat model, make local dev Ollama-first and prove with `agent-chat-endpoint-check.sh`.
- For company-capability questions, do not infer that a capability is unsupported from the Company OS MCP catalog alone. After resolving the canonical company, inspect the repo-local/domain-specific CLI, MCP server and resources, installed skills, dashboard/API surface, scheduler/launchd job, and deployment documentation before reporting absence; distinguish Company OS catalog tools from company-specific MailOps tools.

## 2026-09-03 — Opening the desktop is not build verification

- **Trigger:** The opened native Zeron Connectors screen showed the older eight-connector/monogram UI even though the current source contained newer embedded provider marks.
- **Root cause:** The installed app bundle was older than the source asset changes; opening it only proved Launch Services could open an app, not that it contained the current build.
- **Preventive rule:** Before claiming a native UI preview reflects current work, compare the installed executable/build timestamp or hash with the source/build artifact, and rebuild/reopen when stale. Never replace an installed app or clean shared build caches without explicit authorization.
- **Applied in files/areas:** `external/company-os-desktop/crates/ui/src/company.rs`, `external/company-os-desktop/crates/ui/src/icons.rs`, embedded connector SVG assets, and native build/reopen workflow.
- **Verification:** Source and installed timestamps were compared; the approved rebuild reached native compilation but produced no binary after shared disk space fell to 1.5 GiB, so the stale preview remains explicitly unverified as a current build.

## 2026-09-01 — Capability discovery must cross the Company OS/domain boundary

- **Trigger (user correction or failure):** The assistant said that funding commands did not exist after checking only the exposed Company OS catalog, while Gestion Velora’s funding radar was already deployed through the separate `company-mailops-sales` MCP server, CLI, skill, dashboard, autopilot, and launchd job.
- **Root cause:** Discovery stopped at the platform control-plane catalog and treated an empty catalog result as proof that the company-specific capability was absent. The local repository and deployed MailOps surface were not inspected first.
- **Preventive rule:** For any named-company capability request, identify the canonical company, then search both the Company OS catalog and the domain-specific/local surfaces. For funding, check `funding-scan`, `funding-ask`, `funding-review`, `funding-profile`, `funding-sources`, the `company-mailops-sales` funding MCP tools/resource, `company-funding-radar`, the Funding dashboard, and the funding scheduler before concluding that funding support is unavailable.
- **Applied in files/areas:** `tasks/lessons.md` and `tasks/todo.md`; future capability discovery and answer-generation workflow.
- **Verification that rule worked:** The corrected discovery pass identified the separate MailOps funding interfaces and deployment state supplied by the user; no claim of unsupported funding capability will be made from an empty Company OS catalog result alone.

## Latest Entry

- **Date:** 2026-08-17
- **Trigger (user correction or failure):** The compact follow-up affordance used a vector approximation and the close behavior was not explicitly confirmed against the supplied image.
- **Root cause:** The first pass optimized for a lightweight asset instead of treating the user-provided reference image and reversible disclosure interaction as acceptance criteria.
- **Preventive rule:** When a user supplies a visual asset for a UI affordance, embed that exact asset (or state why it cannot be embedded), and test both open and close transitions on the same control.
- **Applied in files/areas:** `external/company-os-desktop/crates/ui/assets/icons/chief-keef.png`, `crates/ui/src/transcript.rs`, and the native desktop relaunch check.
- **Verification that rule worked:** The exact supplied PNG is now embedded at build time; the same 24px image button sets the panel open/closed state, with tooltip coverage and focused UI compilation/tests.

- **Date:** 2026-07-25
- **Trigger (user correction or failure):** The user warned that a skill/flywheel loop could turn agents into “skilled automata” following reinforced grooves while the product continued to describe the score as advisory and the model as free.
- **Root cause:** Authority analysis considered direct database mutations but underweighted attention and exposure as causal links. The audit also found that the historical CASS loop had been conflated with the canonical selector, while projection-only operator holds and default imperative learned-rule injection were described more strongly than the code justified.
- **Preventive rule:** For every adaptive loop, trace both mutation authority and evidence/exposure causality. Keep canonical admission independent of selectors, calibration, memory, and learned skills; persist the unselected denominator; make learned instructions authority-free and opt-in; never claim a projection governs execution without a transactional race test.
- **Applied in files/areas:** `docs/company-os/FLYWHEEL_ANTI_LOCK_IN_CONTRACT.md`, runtime-inventory anti-coupling and legacy-edge ratchets, canonical admission/hold tests, learned-rule shadow defaults, and Flywheel exposure evidence.
- **Verification that rule worked:** `node scripts/runtime-inventory-contract.mjs` reports no learned/advisory coupling in canonical admission or selector scoring and no growth in the remaining legacy personal-agent edges. Permissioned canonical-admission (17/17), dynamics (10/10), and slate-integrity (2/2) suites passed; independent final reviews found no Critical/Important admission or exposure defects.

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

- **Date:** 2026-06-12
- **Trigger (user correction or failure):** User kept hitting `Worker LLM unavailable for agentic execution. No non-dispatch tool execution observed.`
- **Root cause:** Local runtime was OpenRouter-first with a cloud `:free` model while the reachable provider was Ollama `qwen2.5:1.5b`; the startup resolver also rejected installed `qwen2.5:*` tags as stale before checking local availability.
- **Preventive rule:** Before debugging worker evidence, first prove provider reachability and model availability; for local dev, accept installed Ollama tags and run the AgentChat endpoint gate after any provider/env change.
- **Applied in files/areas:** `web/company-console/.env.local`, `scripts/company-os-up.sh`, `tasks/todo.md`.
- **Verification that rule worked:** Restarted Company OS with `Chat backend: ollama`, `Local model: qwen2.5:1.5b`; `scripts/agent-chat-endpoint-check.sh` passed with `execution_verified=true` and `worker_evidence=true`.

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

## 2026-08-08 — Never manufacture CDP by restarting a running desktop app

- Evidence: the automatic supervisor reached a no-CDP ChatGPT process and invoked `attune-codex.sh` with `HSM_CODEX_FORCE_RESTART=1`; its log showed graceful quit followed by exact-process termination and relaunch. This directly violated the user's requirement that ChatGPT remain open.
- Root cause: one state machine combined two incompatible responsibilities: safe attachment to an existing endpoint and destructive creation of a startup-only endpoint.
- Guardrail: the supervisor is attach-only and the launcher is launch-only. A running app without CDP is an explicit non-destructive blocked state: log once and leave it untouched. Never claim an injected layer can be added to an existing Electron process when its required startup debugging transport is absent.
- Verification: the launcher refusal returned exit 2, ChatGPT stayed on PID 8084, the safe supervisor logged "leaving the app untouched," and launcher/supervisor contract tests passed.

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

## 2026-08-31 — Installed Company OS runtime can lag route source

- Evidence: the live `/workspace/radar` page returned `Outcome Radar unavailable (404)` while the repository `target/debug/hsm_console` contained the registered `outcome-radar` route and the installed `~/.company-os-desktop/runtime-target/debug/hsm_console` did not. Replacing the rebuildable managed runtime with the verified repository binary and restarting the owned API process made Radar return `1 proposals`; the company picker also switched between `Acme Launch Works` and `Gestion Velora Inc.` successfully.
- Guardrail: when a new Company OS route is present in source but unavailable in the desktop UI, fingerprint the actually running managed binary before changing proxy or database code. Runtime publication is part of the route verification contract.
- Verification: `node --test web/company-console/scripts/outcome-radar-surface.test.mjs`, `git diff --check`, and `bash scripts/agent-red-squigglies.sh` passed; the live browser check showed no Radar 404 and preserved the selected Gestion Velora company.

## 2026-09-02 — Never hand off a stale temporary artifact path

- Evidence: the architecture deck was edited under `/private/tmp/claude-501/.../scratchpad/`; that temporary file was later cleaned up, and opening the previously reported path produced `ERR_FILE_NOT_FOUND`.
- Guardrail: before opening or handing off any local artifact, verify the exact path exists. Treat `/private/tmp` scratchpad paths as ephemeral; copy deliverables to a stable repository location before presenting them as openable.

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

## 2026-11-06 — An agent interface must run an agent

- Evidence: the user rejected a keyword-routed research demo presented after requesting a conversational, tool-using agent. A subsequent local model test called the real market tool but invented a number in its written summary.
- Guardrail: distinguish a guided demo from an agent, verify the actual model → tool → result flow in the user-facing interface, and do not present unverified generated numbers as sourced market evidence. State remaining capability limits plainly.
- Verification: `node web/market-desk/tests/local-research-agent.test.mjs` and `node web/market-desk/tests/local-research-workspace.test.mjs`; check a live question in the browser.

## 2026-11-06 — Follow the requested product, not a substitute demo

- Evidence: the user repeatedly supplied a chat-first research interface and fine-grained visual references. Earlier iterations substituted dashboard tabs, generic cards, and finally a conceptual flowchart, leaving the requested evidence-rich interaction and visual quality unfinished.
- Guardrail: implement the user's stated interaction, visual hierarchy, data flow, and named capabilities. Do not replace them with an easier demo, generic diagram, mock data, or a superficially similar feature, or present a partial slice as the requested result. When a requirement cannot be met, state precisely what is missing and keep working on independent requirements. Use the user's references as acceptance criteria, and inspect the real user-facing flow before reporting completion.
- Verification: exercise the requested conversation in the actual browser with real available evidence, compare the resulting cards to the supplied references, and state exactly which requested behaviors remain unverified or unavailable.
- Follow-up evidence (2026-11-13): the user selected the Research desk layout, then asked for OMP and Zeron's overall UI, UX, and visuals. Use their compact session chrome, grouped activity, restrained surfaces, and inspectable output as the visual reference for this research chat. Verify the actual client, including interactive evidence mounts and mobile navigation, with `node web/market-desk/tests/research-desk-browser.test.mjs`.

### 2026-12-14 — Keep native Home usable during setup

The disconnected desktop replaced the composer with six checks, a five-step checklist and a browser handoff. The offline Home test failed on that screen. Open Home to the native composer and put connection details behind Workspace. Keep authorization checks on company records and execution. Verify both directions with `cargo test --manifest-path external/company-os-desktop/Cargo.toml -p zeron-ui --lib offline_home_opens_chat_and_keeps_setup_optional`.

### 2026-12-14 — Check the native Home overlay and the active company together

A project picker test passed while the native screenshot still showed the Home heading across both actions. The bakery fixture also produced the same starter as a disconnected workspace. Check the rendered menu during overlap and base suggestions on verified, matching company records. Verify with `COMPANY_FRONTIER_PNG=/tmp/company-frontier.png cargo test --manifest-path external/company-os-desktop/Cargo.toml -p zeron-ui --lib --features appshots-fixture -- pickers::preview:: company::agent_chat:: company::starters::` and inspect the adjacent company-projects.png.
