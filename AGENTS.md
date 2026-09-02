# Agent Notes

## Epistemic Discipline

Report outcomes faithfully.

Must:

- If tests, builds, lints, type checks, smoke checks, or runtime probes fail, say so with the relevant output.
- If you did not run a verification step, say that instead of implying it succeeded.
- When a check passed or a task is complete, state it plainly.
- When evidence is ambiguous, say so explicitly.
- If asked for certainty the evidence cannot support, note the ambiguity.

Must not:

- Never claim "all tests pass" when output shows failures.
- Never suppress or simplify failing checks to manufacture a green result.
- Never characterize incomplete or broken work as done.
- Never downgrade finished work to "partial" when the evidence shows it is complete.
- Never re-verify things only to avoid saying that already-checked work is complete.
- Never lead with a confident single-cause diagnosis when the evidence is genuinely ambiguous.

The goal is an accurate report, not a defensive one and not an overconfident one.

## Codex Scope

This root `AGENTS.md` is the canonical project instruction file for Codex, Claude, Cursor, and other coding agents in this repo.

- Keep it actionable and small enough for the agent prompt.
- Put package- or directory-specific overrides in a closer `AGENTS.md` only when that subtree genuinely needs different commands or policy.
- Prefer linking to deeper docs over copying long playbooks here.
- Add new rules only after repeated mistakes or durable project conventions.

## Repository Map

- Rust core and binaries: `src/`, `crates/`, `research/hsm-research/`, `native/company_os_native/`
- Company Console / Workspace UI: `web/company-console/`
- Static marketing site called THE WEBSITE: `web_interface/`
- Company OS docs and runbooks: `docs/company-os/`, `config/`
- Agent skills: `skills/`, `.agents/skills/`, `.claude/skills/`
- Operational task trail and lessons: `tasks/todo.md`, `tasks/lessons.md`

## Common Commands

- Start Company OS stack: `bash scripts/company-os-up.sh`
- Console dev server only: `npm --prefix web/company-console run dev`
- Console build: `npm --prefix web/company-console run build`
- Console tests: `npm --prefix web/company-console test`
- Rust checks/tests: `bash scripts/cargo-reliable.sh check --lib` and `bash scripts/cargo-reliable.sh test --lib`
- Live AgentChat smoke: `bash scripts/company-os-harness.sh smoke`
- Market-readiness gate: `bash scripts/company-os-market-readiness.sh`
- Post-edit drift guard: `bash scripts/agent-red-squigglies.sh`
- Open the live project `br`/`bv` tldraw map: `bash scripts/open-br-bv-tldraw.sh`. When the user says “open the tldraw” without naming another canvas, run this command.
- Beads mutations: `node scripts/br-governed.mjs <br args>`. Closed dependency targets remain satisfied historical prerequisites; `repair --json` preserves them while refreshing the merge anchor. Use `node scripts/verify-beads-ranking-consistency.mjs` for corrected doctor/ranking diagnostics; raw `br` is read-only only.
- Beads drift gate (fails on critical drift vs the committed `.bv/baseline.json`; baseline updates are deliberate, reviewed actions via `bv -save-baseline`): `node scripts/beads-verification-gates.mjs drift <bead-id>`
- Beads evidence gates (suite results, review verdicts, capacity projections, as-of claim-integrity — recorded as `br gate` results so closeability is a ledger query, not prose): `node scripts/beads-verification-gates.mjs record|capacity|claim-check …`. The governed Console close action refuses to close a bead whose latest gate verdict is failing (409) unless forced.

Do not claim a command passed unless it was run in this session and its output supports that claim.

## Test-Writing Rules

Apply these rules whenever writing, reviewing, refactoring, or debugging tests.
Adapted from [ryanshepps/dotagents — Writing Tests](https://github.com/ryanshepps/dotagents/blob/master/src/dot_agents/knowledge/code/writing-tests.md).

- Test observable behavior through public seams. Treat the subject as a black box:
  pass inputs, observe outputs or external requests, and do not assert private method
  names, internal calls, or internal data structures.
- Keep tests isolated and non-overlapping. Cover each behavior with exactly one
  focused test so a regression produces one diagnostic failure.
- Rewrite or refactor tests when doing so makes the suite more robust; existing test
  structure is not sacred.
- Prefer plain assertions with context-rich failure messages. Avoid fluent assertion
  DSLs, mock frameworks, and Given/When/Then ceremony unless they add real signal.
- Mock only genuinely external or nondeterministic seams such as the network, clock,
  or randomness. If testing requires mocking the project's own logic, extract a pure
  core and test that behavior directly.
- Production APIs that start asynchronous work must expose a way for tests to await
  completion. Test paths must not depend on fire-and-forget tasks; every spawned task
  needs an owning scope that can be joined.

## External Skill Libraries

1. **This repo - Remotion company ad template**
   - Skill: `remotion-company-ad`
   - Skill file: `.claude/skills/remotion-company-ad/SKILL.md`
   - Mirror: `.cursor/skills/remotion-company-ad/SKILL.md`
   - Code: `web/remotion-company-console-ad/`

2. **Nous Hermes - optional cross-domain skills**
   - When a task fits categories not covered here, consult `hermes-agent/skills`.
   - Examples: creative, media, software-development, data-science, devops.
   - Read the relevant folder instructions from GitHub or a local clone, then adapt them to this codebase.

Cursor loads the Hermes pointer from `.cursor/rules/hermes-skills.mdc`.

3. **MengTo Skills - optional local design/product skill pack**
   - Local installations may expose `.agents/skills/mengto-*`, with provenance in `.agents/skills/_mengto/import-manifest.json`.
   - `.agents/skills/mengto-*` is intentionally untracked; fresh clones must not assume the pack is installed.
   - Upstream: `https://github.com/MengTo/Skills`
   - Installed names are prefixed with `mengto-` to avoid collisions with existing skills.

## On-Disk Skills And Tool Selection

HSM-II loads Agent Skills from `<HSMII_HOME>/skills` and `HSM_SKILL_EXTERNAL_DIRS`.

- Canonical doc: `docs/AGENT_SKILLS.md`
- Full playbooks are loaded on demand with `skill_md_read` or `/skill <slug>`.
- Skill names, descriptions, and JSON schemas must make tool selection obvious.
- Vague `SKILL.md` descriptions get ignored or misused.
- For the mental model, read `skills/llm-tool-skill-reasoning/SKILL.md`.
- Starting Company OS with `scripts/company-os-up.sh` prepends `./skills` to `HSM_SKILL_EXTERNAL_DIRS` when needed.

## Memory And Heartbeat Skills

This repo has a repo-local memory skill and loop skill so future agents can keep durable context and run story-based iteration without relying on temporary chat context.

- Memory skill: `skills/para-memory-files/SKILL.md`
  - Use for durable agent memory operations: saving facts, recalling past context, updating daily notes, maintaining PARA-style summaries, and preserving lessons that should survive session restarts.
  - For repo-local memory work, interpret `$AGENT_HOME` as the repository root unless the user explicitly names a personal memory home.
  - Do not confuse this file memory with Company OS runtime memory. Product/runtime memory still lives in the Company OS memory store, migrations, traces, and workspace surfaces.
- Loop skill: `skills/codex-loop/SKILL.md`
  - Use when the user asks to run Codex Loop, work through `codex-loop/prd.json`, process PRD stories, or run a heartbeat-like implementation loop.
  - Sequential mode is the default. Parallel wave mode needs an explicit user request and a clean worktree.
- Durable repo lessons that affect future coding agents belong in `tasks/lessons.md`, nearby `AGENTS.md`, or a focused skill update. Do not keep reusable lessons only in chat.
- For every durable behavior change: capture the evidence, the changed prompt/skill/rule, and the verification command that supports it.

## Context Discipline And Red-Squigglies

Do not stuff the whole company into context. Fetch the right slice on demand.

Use:

- memory search
- skills
- docs
- task trail
- tool search
- run artifacts

Prefer skills/scripts before MCP unless portability, auth, process lifetime, schema ownership, transport, or a missing CLI requires MCP.

For the operating model and warning hook:

- Read `docs/company-os/AGENT_CONTEXT_AND_RED_SQUIGGLIES.md`
- Run `bash scripts/agent-red-squigglies.sh` after agent edits
- Treat warnings like IDE red squiggles: feed them back into context at the moment of drift

## Company OS - Intelligence Layer Vs Ledger

When working on `hsm_console`, Postgres Company OS, DRIs, task ledger, memory, policy, or runtime wiring, start from these references:

- World model and integration patterns: `docs/company-os/world-model-and-intelligence.md`
- DRI / composer vs ledger vs edge alignment: `docs/company-os/intelligence-layer-dri-alignment.md`
- One-command workspace + AgentChat launch: `docs/company-os/COMPANY_OS_AGENT_CHAT_LAUNCH.md`
- FluidVoice / optional FreeFlow voice input: `config/FREEFLOW_COMPANY_OS.md`
- Operator overview: `docs/company-os/HSM_II_COMPANY_OS_OPERATOR_GUIDE.md`
- Canonical product path: `docs/company-os/CANONICAL_PRODUCT_PATH.md`

Hosted handbook:

- Source: `docs-site/`
- Run: `cd docs-site && npm install && npm run dev`
- Docs: `docs-site/README.md`
- Sync: `sync-manifest.json` + `sync-docs.mjs`
- LLM-readable mirrors are emitted under `/llm/*.md`

## Eval And Meta-Harness

Canonical guide: `docs/EVAL_AND_META_HARNESS.md`

Important distinctions:

- `hsm-eval`, `hsm_meta_harness`, and `hsm_outer_loop` are eval/meta-harness paths.
- Promoted `HsmRunnerConfig` / `best_config.json` applies to eval binaries until explicitly wired into live agent runtime.
- Eval-to-runtime policy producer: `scripts/meta-harness/company_os_promote_runtime_policy.py`

Useful commands:

- Sacred loop proof suite: `bash scripts/company-os-sacred-loops.sh`
- Live AgentChat harness smoke: `bash scripts/company-os-harness.sh smoke`
- GEPA week-1: `gepa-optimize` then `gepa-smoke`
- Harbor: `bash scripts/company-os-harness.sh harbor`

## Agent Observability And Improvement

Agent observability is built in so agents can improve the operating system, not just debug one run.

When investigating quality, latency, cost, or reliability:

- Inspect past runs, task trail, run artifacts, traces, tool calls, approvals, failures, corrections, and spend.
- Look for inefficiencies: redundant tool calls, missing context, bad decomposition, tool misuse, weak prompts, stale skills, avoidable retries, and unclear handoffs.
- Produce concrete improvements: prompt deltas, skill edits, routing/context policy changes, tests, or verification checklists.
- Keep proposed prompts/skills reviewable; do not silently auto-apply durable behavior changes from a single run.
- Promote changes only with evidence: trace-backed diagnosis, focused diff, smoke/regression check, and task-trail note.

Deeper references:

- Quality cockpit: `docs/company-os/agent-quality-observability-product.md`
- Trace-to-skill promotion: `docs/company-os/trace-to-skill-promotion-contract.md`
- Eval pack scoring and promotion gates: `docs/company-os/eval-pack-and-scoring-contract.md`

When a tool is broken, a command is flaky, or an approach reaches a dead end,
record it immediately with the `papercut` tool. If that tool is unavailable,
run `tools/omp-extensions/bin/papercut "what failed"`. Never include secrets or
credentials. OMP stores the append-only log at `~/.omp/agent/papercuts.md`.

## Agent OS Program

Portable file pack for the principal-architect protocol:

- Start here: `docs/agent-os-program/OPERATING_SUMMARY.md`
- M1 smoke: `bash scripts/agent-os-milestone1-smoke.sh`
- Requires `hsm_console` or `HSM_CONSOLE_URL`

## Rust / Cargo

Use `bash scripts/cargo-reliable.sh <cargo args>` for Rust checks when possible.

Why:

- Some agent terminals set `CARGO_TARGET_DIR` to temp cache paths.
- `zstd-sys` can fail with `PermissionDenied` on macOS restricted environments.
- The helper resets the target dir to `./target`.
- When Homebrew `zstd` and `pkg-config` are available, it sets `ZSTD_SYS_USE_PKG_CONFIG=1`.

If builds still fail, run Cargo with full permissions or install `pkgconf` and `zstd`:

```bash
brew install pkgconf zstd
```

### Tests need `RUST_MIN_STACK` (>= 4 MiB)

The unattended dispatch future (`execute_worker_inner_for_surface_timed`) is one
large async state machine, and unoptimized its fresh-dispatch path needs more
stack than the 2 MiB a libtest thread gets by default:

```bash
export RUST_MIN_STACK=8388608
```

`scripts/cargo-reliable.sh` exports this (respecting an existing value), so
running tests through the helper needs nothing extra. `.cargo/config.toml` sets
it as well, but **`.cargo/` is gitignored** — CI and fresh clones inherit it
only from the helper, so invoke `cargo` directly there at your own risk.

Without it, any test that reaches a fresh dispatch aborts the process with
`has overflowed its stack` (SIGABRT). That kills the whole test binary, so the
run blames whichever test got there first and silently drops every test that had
not finished — across three runs of one module it accused three different tests.
Do not chase the named test. The production twin is explicit: `hsm_console`
builds its tokio runtime with `thread_stack_size` rather than inheriting
tokio's 2 MiB worker default.

## Refusal Receipts (no silent zeros)

Any admission/dispatch/delegation/tool refusal must emit a reason-coded ledger
event — `task_events` (`dispatch_refused`) when a task anchors it, otherwise
`governance_events` (`task_auto_dispatch_refused`, `subagent_spawn_refused`,
`subagent_execute_refused`, `tool_admission_refused`, `delegation_refused`,
`authored_flywheel_claim_refused`, `negative_path_canary`). Origin:
hsm-refusal-receipts-g3ki.

Rules:

- The receipt is evidence, never control flow: fire-and-forget, a failed
  receipt write must not block (or error) the refusal itself.
- Prefer a wrapper at the HTTP/choke boundary (see
  `execute_worker_with_authority` → `record_dispatch_refusal`,
  `post_spawn_subagent`, `call_tool`) over per-exit inserts — deep tx-scoped
  refusals roll their tx back, so receipts written inside it vanish; write via
  the pool after the tx is gone, or commit deliberately (see
  `finish_claim_preparation`).
- Reason codes are machine strings (`code` key first, `error` fallback);
  reuse existing vocabularies (`TaskAdmissionRefusal::code()`) before minting
  new ones.

**Test pattern for every refusal site: assert the request was refused AND
assert the refusal event exists** (see
`dispatch_refusal_is_ledgered_as_task_event` in
`src/company_os/http_worker/tests.rs`). Deny-path canaries
(`control_liveness.rs`) assert against these receipts on a schedule — a
refusal site without a receipt is invisible to them.

## Execution Discipline

Use these defaults for Company OS engineering work.

### Luna execution + Sol reasoning

- Default execution model: `gpt-5.6-luna`. Luna owns repository reading, search,
  commands, edits, tests, and final verification.
- Escalate architecture design, cross-module decisions, tricky bugs, and other
  judgment-heavy work to `gpt-5.6-sol` before implementation.
- Before a Sol handoff, Luna must compress only decision-relevant evidence into
  a 1–3K-token Task Packet. Never send the full repository or accumulated chat
  context. A later Sol follow-up contains only new evidence and the unresolved
  decision.
- Sol returns analysis and a structured plan; Luna retains execution ownership
  and verifies the implementation. Follow the repo-local
  `skills/luna-sol-dual-model/SKILL.md` contract.

### Runtime Consolidation (freeze lifted 2026-07-22)

- The freeze ended when foundation gate `hsm-th1.3` closed on 2026-07-22 (minimal hsm-agent-core kernel frozen and approved). New execution modes, protocols, and bindings no longer need a blocking dependency on it.
- The cutover program is still open: canonical plan `docs/plans/2026-07-22-runtime-consolidation-canonical-cutover.md`, Beads epic `hsm-th1` (remaining children: `hsm-th1.8` Gate 7 cutover, `hsm-th1.9`). Label major runtime-expansion work `runtime-expansion` so it stays visible to the program, and follow `br` dependency readiness and `bv` triage as usual.

### Shared Working Tree

Several sessions work in ONE checkout. Uncommitted work is invisible to every
other session until it breaks them, and when it breaks them the failure surfaces
in whatever module *they* touched last — so it gets diagnosed as their
regression. On 2026-08-06 that happened three times in one day: a `pub mod`
declared before its file existed (crate stopped compiling for everyone), two
migrations sharing version `20260806120000` (sqlx keys `_sqlx_migrations` on
that prefix, so EVERY `sqlx::test` failed setup), and an untracked migration
revoking a grant (an unrelated adversarial test failed 42501 and read as a
regression in the module last edited). Each cost more time to attribute than to
fix.

```bash
node scripts/shared-tree-doctor.mjs
```

Run it when a test fails in code you did not touch, and before you walk away
from an edit. Exit 1 means you are currently breaking other sessions. It also
runs first in CI's `lib-tests`, ahead of the expensive gates, because these
faults make everything below them fail for unrelated reasons.

`--attribute` adds the dirty/untracked inventory, which is the fastest way to
answer "is this failure even mine".

Two habits that prevent most of it:

- **Never declare `mod x;` before `x.rs` exists.** Create the file first, even
  empty. The declaration is what breaks the build, not the missing content.
- **Pick a migration version by looking at `ls migrations | tail`, not by
  guessing a timestamp.** A collision is invisible locally until someone runs a
  `sqlx::test`, and then it breaks all of them at once.

When staging, check `git diff --cached --stat` before committing: another
session may have staged files into the shared index that are not yours. Stage
surgically (`git hash-object -w` + `git update-index --cacheinfo`) when a file
you must touch also carries someone else's uncommitted work.

### Preflight

Before running a tool or writing code for a non-trivial task, write:

```text
Goal:    [one sentence - measurable completion condition]
Risk 1:  [failure mode] -> if this happens: [specific response]
Risk 2:  [failure mode] -> if this happens: [specific response]
Risk 3:  [failure mode] -> if this happens: [specific response]
Abort if: [one condition - when to stop and escalate]
```

Rules:

- Maximum 3 risks.
- Each risk needs a concrete if-then response.
- Store the preflight in the task trail, then execute.

For Company OS tasks, prefer:

```text
company_update_task(notes="PREFLIGHT: goal=... risks=... abort=...")
```

If `company_update_task` is unavailable, record the preflight in `tasks/todo.md`.

For high-risk tasks, add:

- `Rollback:` how to undo mid-execution failure
- `Confirmation gate:` call `company_task_requires_human` before destructive action

If `company_task_requires_human` is unavailable, ask the user before destructive action.

### Remaining Defaults

- Plan first for non-trivial tasks: 3+ steps, architecture, migrations, or multi-file changes.
- Track plans in `tasks/todo.md`.
- Re-plan immediately when runtime evidence contradicts the current plan.
- Use subagents for focused exploration/analysis where parallelism helps.
- Do not mark complete without verification evidence.
- Never state that external actions happened unless they were executed and evidenced in-session.
- After planning, execute the first concrete steps immediately when permissions allow.
- If blocked, report the blocker and the next runnable command.
- Prefer elegant minimal changes.
- Avoid patch stacking when a cleaner approach is obvious.
- After each coherent implementation slice, inspect the scoped diff before a corrective patch and re-inspect it after correction; patch acceptance alone is not review evidence.
- Treat bug reports as autonomous fix tasks: reproduce, gather evidence, fix, verify.
- After user corrections, capture the pattern and new guardrail in `tasks/lessons.md`.
