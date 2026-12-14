# Agent Notes

The map, the commands, and where this repo's rules are enforced. A rule here is a check that fails with a one-line correction: a commit hook, a push check, a command block, or a test. A rule that cannot be checked does not go in this file, and a commit hook holds it to 60 lines. The closest `AGENTS.md` adds package specifics; `CLAUDE.md` imports this file. Several sessions share the main checkout, so its uncommitted files may be another session's work.

## Repository Map

- Rust core and binaries: `src/`, `crates/`, `research/hsm-research/`, `native/company_os_native/`
- Company Console / Workspace UI: `web/company-console/`
- Static marketing site called THE WEBSITE: `web_interface/`
- Company OS docs and runbooks: `docs/company-os/`, `config/`
- Agent skills: `skills/`, `.agents/skills/`, `.claude/skills/`
- Operational task trail and lessons: `tasks/todo.md`, `tasks/lessons.md`

## Commands

- Start Company OS: `bash scripts/company-os-up.sh`. Live AgentChat smoke: `bash scripts/company-os-harness.sh smoke`. Market-readiness gate: `bash scripts/company-os-market-readiness.sh`.
- Console: `npm --prefix web/company-console run dev` (also `build`, `test`, `typecheck`).
- Rust: `bash scripts/cargo-reliable.sh check --lib` and `test --lib`. Builds take turns machine-wide (`bash scripts/build-queue.sh status`); `bash scripts/install-rustc-queue-wrapper.sh --check` reports whether raw `cargo` joins the same queue.
- Rust edit loop, for repeated focused work in `crates/`: `HSM_CARGO_ENGINE=ra-jit bash scripts/cargo-reliable.sh test -p <crate> --lib <filter>` (also `build`, `run`). Setup, fallback detection and ordinary-rustc verification: `docs/RUST_TEST_FEEDBACK.md`.
- Rust worktree: `cd "$(bash scripts/worktree-slots.sh claim --new-branch <name>)"`, unset `CARGO_TARGET_DIR`/`HSM_CARGO_TARGET_DIR`, and `bash scripts/worktree-slots.sh release` once committed.
- Local gate by hand (GitHub CI is billing-blocked): `bash scripts/check-before-commit.sh [paths]`, `bash scripts/check-before-push.sh [--rust]`. Runbook: `docs/LOCAL_CHECKS_AND_CI.md`.
- Beads writes: `node scripts/br-governed.mjs <br args>`. Evidence gates: `node scripts/beads-verification-gates.mjs`. Rules: `docs/company-os/GOVERNED_BEADS_OPERATIONS.md`.
- Red/green regression proofs: `bash scripts/regression-mutation-check.sh` (`tests/mutations/`).
- Who broke the shared tree: `node scripts/shared-tree-doctor.mjs --attribute`. Drift warnings: `bash scripts/agent-red-squigglies.sh`.
- Record a broken tool or dead end: `tools/omp-extensions/bin/papercut`. Open the `br`/`bv` tldraw map: `bash scripts/open-br-bv-tldraw.sh`.

## What Fails, And Where

- Commit (`.githooks/pre-commit`): duplicate migration versions, a column change on a whole-row ledger table without a rebase, secrets, rustfmt, Pyflakes, shellcheck errors, console oxlint, inline fallback model names, `len()/4` token estimates, and this file over 60 lines.
- Push (`scripts/check-before-push.sh`): the commit hooks over the branch, gitleaks over its commits, golden trajectory replay, the plugin-ring contract, console and `services/*` typechecks, console tests that `npm test` does not run (shrink-only allowlist), the test suites of touched `services/*` packages, and the agent hook tests.
- Agent shell commands (`.cass/traumas.jsonl`, through the PreToolUse hook): file-discarding git (`checkout --`, `restore`, `reset --hard`, `clean -f`), raw `br` writes, bare `pre-commit run`, `--no-verify` or a repointed `core.hooksPath`, and broad staging (`git add -A`, `git commit -a`) in the shared checkout.
- `scripts/cargo-reliable.sh`: low disk, and a filtered test run that selects zero tests (exit 66).

## Read Before Changing

- Before designing, implementing, or reviewing any frontend, read [the HSM-II Visuals Bible](docs/HSM_II_VISUALS_BIBLE.md) as the default design reference and apply [the hsm-ii-visuals skill](skills/hsm-ii-visuals/SKILL.md). Explicit user references and package-specific requirements take precedence over these defaults.
  Inspect relevant [portfolio examples](docs/visuals/index.html) and reuse the target surface’s components and tokens.
  Verify rendered desktop and mobile layouts, interactions, and accessibility. Report gaps and record user design corrections in the Visuals Bible’s Corrections section.
- Skills or tools: `docs/AGENT_SKILLS.md`, `skills/llm-tool-skill-reasoning/SKILL.md`
- Work from several sessions, or migrations: `docs/company-os/SESSION_INTEGRATION.md`
- Several agent sessions editing the main checkout at once (ovnfs checkouts, `diff`, `apply`): `docs/OVNFS_AGENT_CHECKOUTS.md`
- Repo memory: `skills/para-memory-files/SKILL.md`. Codex Loop or PRD stories: `skills/codex-loop/SKILL.md`
- The Remotion company ad: `.claude/skills/remotion-company-ad/SKILL.md`
- Runtime, task ledger, memory, policy, DRI: `docs/company-os/world-model-and-intelligence.md`, `docs/company-os/intelligence-layer-dri-alignment.md`
- Onboarding, canonical product path: `docs/company-os/CANONICAL_PRODUCT_PATH.md`, `docs/company-os/COMPANY_OS_AGENT_CHAT_LAUNCH.md`, `docs/company-os/HSM_II_COMPANY_OS_OPERATOR_GUIDE.md`
- Voice input: `config/FREEFLOW_COMPANY_OS.md`. Evaluation, meta-harness: `docs/EVAL_AND_META_HARNESS.md`
- Decision engines: `docs/company-os/decision-engine.md`. Living world: `docs/company-os/LIVING_WORLD.md`
- Route families, `company_*` tools, boot hooks, root Cargo features: `docs/company-os/PLUGIN_RING.md`
- Token counting or budgets: `docs/company-os/TOKEN_COUNTING.md`
- Agent quality, latency, cost, reliability: `docs/company-os/agent-quality-observability-product.md`, `docs/company-os/trace-to-skill-promotion-contract.md`, `docs/company-os/eval-pack-and-scoring-contract.md`
- Refusals and their receipts: `docs/company-os/APPROVALS_AND_RECEIPTS.md`
- Agent OS program: `docs/agent-os-program/OPERATING_SUMMARY.md`. Hosted handbook: `docs-site/README.md`, `docs-site/sync-manifest.json`, `docs-site/sync-docs.mjs`
- Runtime expansion or cutover: `docs/plans/2026-07-22-runtime-consolidation-canonical-cutover.md` and Beads epic `hsm-th1` (status lives in the ledger)
