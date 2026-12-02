# Agent Notes

## Instruction Hierarchy

This is the canonical project instruction file for coding agents in this repository.

- Apply this file first, then the closest `AGENTS.md` for the path being changed.
- `CLAUDE.md` imports this file so Claude receives the same root policy.
- Keep durable, repo-wide behavior here. Put package-specific rules in closer files and branch-specific playbooks behind explicit **Read when:** pointers.
- Add a rule only after repeated mistakes or a durable project decision.

## Evidence And Scope

Report outcomes exactly as the evidence supports.

- State failed tests, builds, lints, type checks, smoke checks, and runtime probes with the relevant output.
- State when a verification step was not run; never imply that it passed.
- Say plainly when a check passed or an implementation is complete.
- Describe ambiguous evidence as ambiguous; do not force a single-cause diagnosis.
- Never claim an external action occurred unless it was executed and evidenced in this session.
- For review, explanation, diagnosis, and status requests, inspect and report without making unrelated changes.
- For implementation changes, run verification proportional to the risk and report the exact checks. Do not re-run already-sufficient checks merely to avoid declaring completion.

## Repository Map

- Rust core and binaries: `src/`, `crates/`, `research/hsm-research/`, `native/company_os_native/`
- Company Console / Workspace UI: `web/company-console/`
- Static marketing site called THE WEBSITE: `web_interface/`
- Company OS docs and runbooks: `docs/company-os/`, `config/`
- Agent skills: `skills/`, `.agents/skills/`, `.claude/skills/`
- Operational task trail and lessons: `tasks/todo.md`; read `tasks/lessons-view.md` (short current rules), append to `tasks/lessons.md` (archive)

## Common Commands

- Start Company OS: `bash scripts/company-os-up.sh`
- Console dev server: `npm --prefix web/company-console run dev`
- Console build: `npm --prefix web/company-console run build`
- Console tests: `npm --prefix web/company-console test`
- Console typecheck: `npm --prefix web/company-console run typecheck` (red-squigglies runs it when Console TypeScript changes)
- Rust check/test: `bash scripts/cargo-reliable.sh check --lib` and `bash scripts/cargo-reliable.sh test --lib`
- Build queue: compiles through `cargo-reliable.sh` take turns machine-wide, one at a time; prefer it over raw `cargo` so builds do not swap the host. `bash scripts/build-queue.sh status` shows the line; `HSM_BUILD_QUEUE_TIMEOUT_SECS` bounds the wait.
- Live AgentChat smoke: `bash scripts/company-os-harness.sh smoke`
- Market-readiness gate: `bash scripts/company-os-market-readiness.sh`
- Post-edit drift guard: `bash scripts/agent-red-squigglies.sh`
- Open the default `br`/`bv` tldraw map: `bash scripts/open-br-bv-tldraw.sh`

Do not claim a command passed unless it ran in this session and its output supports that claim.

## Commit Hooks And Local Checks

GitHub-hosted CI is billing-blocked, so local hooks are the gate. Runbook: `docs/LOCAL_CHECKS_AND_CI.md`.

- `git commit` runs `.githooks/pre-commit`, which runs `.pre-commit-config.yaml` on staged files through `scripts/check-before-commit.sh`. The hooks are check-only and finish in about 2 s. `git push` runs `scripts/check-before-push.sh`, which also typechecks the console and each `services/*` package the branch touched.
- Before committing, run `bash scripts/check-before-commit.sh` (staged files) or `bash scripts/check-before-commit.sh path/a.rs path/b.ts`. Before pushing, run `bash scripts/check-before-push.sh`, adding `--rust` for a gated `cargo check`.
- `git commit` and `git push` run `scripts/check-before-commit.sh` (staged files) and `scripts/check-before-push.sh` (branch diff) on their own, through the dispatcher `scripts/install-git-hook-dispatch.sh` installs. Run either by hand for earlier feedback; `--rust` adds a gated `cargo check` to the push check.
- Do not call pre-commit directly. A bare `pre-commit run` or `--from-ref` stashes other sessions' unstaged edits in this shared checkout. The wrapper always passes `--files` and retries runs that failed only because another session saved a file mid-run.
- Never commit with `--no-verify` and never weaken a hook to get a commit through. Fix the cause, or report the failure with its output.
- Keep commit-time hooks fast: no Rust compilation, no full test suites, no auto-fixers. Slower checks belong in `scripts/check-before-push.sh`.

## Test-Writing Rules

Apply these rules when writing, reviewing, refactoring, or debugging tests.

- Test observable behavior through public seams; avoid assertions about private methods, calls, or data structures.
- Keep each test focused and non-overlapping so one regression produces one useful failure.
- Prefer plain assertions with contextual messages. Use mock frameworks or fluent DSLs only when they add signal.
- Mock genuinely external or nondeterministic seams. If internal logic requires mocking, extract and test a pure core.
- Every asynchronous production API needs an awaitable completion seam; tests must own and join spawned work.
- Prove a new regression test fails without the fix: remove the fix, watch it go red, restore it. A test that passes either way is not coverage, and it reads as coverage forever. `scripts/regression-mutation-check.sh` replays committed proofs of this kind.
- A filtered run that executes zero tests is not evidence. `scripts/cargo-reliable.sh test` exits 66 for it; for other runners, confirm the selected count is nonzero.

## Skills And Progressive Context

Fetch the relevant slice of context instead of loading the whole company.

- **Read when choosing or authoring skills/tools:** `docs/AGENT_SKILLS.md` and `skills/llm-tool-skill-reasoning/SKILL.md`.
- **Read when explaining, configuring, or exporting the Codex harness:** `.codex/README.md`. Distinguish instructions, warnings, and conditional gates; configuration alone does not prove live enforcement.
- **Read when combining work from different sessions or reconciling database migrations:** `docs/company-os/SESSION_INTEGRATION.md`. Prepare explicit commits in an isolated candidate with `scripts/company-os-integrate.mjs`; verify fresh and upgrade databases there before shared rollout. Schema-only evidence does not establish application integration.
- **Read when preserving durable repo memory:** `skills/para-memory-files/SKILL.md`. For repo-local memory, treat `$AGENT_HOME` as the repository root unless the user names another home.
- **Read when running Codex Loop or PRD stories:** `skills/codex-loop/SKILL.md`. Sequential mode is the default; parallel waves require an explicit request and a clean worktree.
- **Read when producing the Remotion company ad:** `.claude/skills/remotion-company-ad/SKILL.md`.
- Prefer an existing skill or script before adding MCP unless auth, lifecycle, portability, schema ownership, transport, or a missing CLI requires MCP.
- After agent edits, run `bash scripts/agent-red-squigglies.sh`; use `--strict` only when warnings should fail the gate. Operating model: `docs/company-os/AGENT_CONTEXT_AND_RED_SQUIGGLIES.md`.
- Put durable lessons in `tasks/lessons.md`, a closer `AGENTS.md`, or a focused skill update, with evidence and a verification command.

## Domain Context Pointers

- **Read when changing Company OS runtime, task ledger, memory, policy, or DRI wiring:** `docs/company-os/world-model-and-intelligence.md` and `docs/company-os/intelligence-layer-dri-alignment.md`.
- **Read when changing onboarding or the canonical product path:** `docs/company-os/CANONICAL_PRODUCT_PATH.md`, `docs/company-os/COMPANY_OS_AGENT_CHAT_LAUNCH.md`, and `docs/company-os/HSM_II_COMPANY_OS_OPERATOR_GUIDE.md`.
- **Read when changing voice input or FluidVoice/FreeFlow integration:** `config/FREEFLOW_COMPANY_OS.md`.
- **Read when changing evaluation or meta-harness behavior:** `docs/EVAL_AND_META_HARNESS.md`.
- **Read when adding or changing a decision engine behind `company_decision_solve`:** `docs/company-os/decision-engine.md`.
- **Read when changing the living world (prompt-built definitions, `company_world_*` tools, the World page):** `docs/company-os/LIVING_WORLD.md`.
- **Read when adding a Company OS route family, a `company_*` tool, an `hsm_console` boot hook, or a root Cargo feature:** `docs/company-os/PLUGIN_RING.md`. Product families are Cargo features behind `full`; the core chain never merges a family module directly.
- **Read when changing token counting or a token budget:** `docs/company-os/TOKEN_COUNTING.md`. Count through `hsm_agent_context::TokenCounter`; do not hand-roll `len() / 4`.
- **Read when investigating agent quality, latency, cost, or reliability:** `docs/company-os/agent-quality-observability-product.md`, `docs/company-os/trace-to-skill-promotion-contract.md`, and `docs/company-os/eval-pack-and-scoring-contract.md`.
- **Read when working on the Agent OS principal-architect program:** `docs/agent-os-program/OPERATING_SUMMARY.md`.
- **Read when changing the hosted handbook:** `docs-site/README.md`, `docs-site/sync-manifest.json`, and `docs-site/sync-docs.mjs`.
- **Read when expanding or cutting over the runtime:** `docs/plans/2026-07-22-runtime-consolidation-canonical-cutover.md` and current Beads epic `hsm-th1`. Derive current status from the ledger rather than this file; label major expansion work `runtime-expansion`.

## Beads Discipline

- Use `node scripts/br-governed.mjs <br args>` for mutations; raw `br` is read-only.
- Closed dependency targets remain satisfied historical prerequisites. Use governed `repair --json` to refresh the merge anchor.
- Use `node scripts/verify-beads-ranking-consistency.mjs` for corrected doctor/ranking diagnostics.
- Run `node scripts/beads-verification-gates.mjs drift <bead-id>` for drift and `record|capacity|claim-check` for evidence gates. Baseline updates are deliberate reviewed actions.
- When an epic comes from a plan document, run `node scripts/beads-verification-gates.mjs transfer <epic-id> --plan <path>` before implementation and before closing the epic. Anchor rules: `docs/company-os/GOVERNED_BEADS_OPERATIONS.md`.

## Shared Working Tree

Several sessions may use this checkout simultaneously. Preserve unrelated dirty files and never reset or broadly stage them as cleanup.

- Store durable conversation history and checkpoints outside disposable checkouts and worktrees by default. Key them by stable session/run identity; keep workspace paths as provenance. Worktree or credential-bridge cleanup must not delete history. Preserve legacy stores and refuse silent replacement during a default-path change.

- Run `node scripts/shared-tree-doctor.mjs --attribute` when a failure appears outside edited scope and before leaving an edit. Exit 1 is a fatal shared-tree condition.
- Create a module file before declaring `mod x;`.
- Inspect existing migration versions before choosing a new one.
- Before committing, inspect `git diff --cached --stat`; stage only your files and avoid overwriting another session's changes.

## Agent Observability

When investigating agent quality or reliability, inspect run artifacts, traces, tool calls, approvals, corrections, failures, and spend. Turn evidence into reviewable prompt, skill, routing, test, or policy changes; do not silently promote durable behavior from one run.

When a tool is broken, a command is flaky, or an approach reaches a dead end, record a secret-free papercut with the `papercut` tool or `tools/omp-extensions/bin/papercut`.

## Execution Discipline

### Preflight

Before mutating code or project state for a non-trivial task, post a compact preflight in commentary:

```text
Goal:    [measurable completion condition]
Risk 1:  [failure mode] -> [specific response]
Risk 2:  [failure mode] -> [specific response]
Risk 3:  [failure mode] -> [specific response]
Abort if: [condition requiring escalation]
```

- Use at most three risks, each with a concrete response.
- For high-risk work, add a rollback and obtain confirmation before destructive action.
- Record the preflight in an existing Company OS task when the task and `company_update_task` are available.
- Do not create or modify repository task files solely to store a preflight for a read-only request or when no task trail was requested.

### Working Defaults

- Plan first for work with three or more steps, architecture, migrations, or multi-file changes; begin execution when permissions allow.
- Use focused subagents when available and useful; retain ownership of integration and verification.
- **Read when a complex architecture decision or tricky cross-module bug may benefit from dual-model reasoning:** `skills/luna-sol-dual-model/SKILL.md`. Apply it only when the current client exposes the required models and handoff controls.
- Re-plan when runtime evidence contradicts the plan.
- Treat bug reports as autonomous fix tasks: reproduce, gather evidence, fix, and verify.
- Prefer minimal coherent changes. Inspect the scoped diff after each implementation slice and after corrective patches.
- For implementation work, completion requires proportionate verification evidence. For read-only work, report what was inspected and which checks were not applicable or not run.
- If blocked, state the blocker and the next runnable action.
- After a user correction reveals a reusable pattern, add the evidence-backed guardrail to `tasks/lessons.md`, a closer `AGENTS.md`, or the relevant skill when the request authorizes durable edits.
