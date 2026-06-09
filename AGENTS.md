# Agent notes

## External skill libraries

1. **This repo — Remotion company ad template**  
   Skill: **`remotion-company-ad`** → `.claude/skills/remotion-company-ad/SKILL.md` (mirror: `.cursor/skills/remotion-company-ad/SKILL.md`).  
   Code: **`web/remotion-company-console-ad/`**.

2. **Nous Hermes — optional cross-domain skills**  
   When a task fits categories not covered here, consult **[hermes-agent/skills](https://github.com/NousResearch/hermes-agent/tree/main/skills)** (e.g. creative, media, software-development, data-science, devops). Read the relevant folder’s instructions from GitHub (or clone the repo) and adapt to this codebase.

Cursor loads the Hermes pointer from **`.cursor/rules/hermes-skills.mdc`**.

## On-disk skills and tool selection

HSM-II loads **Agent Skills** from `<HSMII_HOME>/skills` and **`HSM_SKILL_EXTERNAL_DIRS`** (see **`docs/AGENT_SKILLS.md`**). The catalog stays small in context; agents pull full playbooks with **`skill_md_read`** / `/skill <slug>`. Models pick tools and skills the same way they pick functions: **name, description, and JSON argument schemas** must make the match obvious—vague `SKILL.md` descriptions get ignored or misused. For a concise mental model (Claude-style `tool_use`, Hermes-style function calling, progressive disclosure, pitfalls), read skill **`llm-tool-skill-reasoning`** (`skills/llm-tool-skill-reasoning/SKILL.md`). Starting Company OS from the repo prepends **`./skills`** via `scripts/company-os-up.sh` when that path is not already listed in `HSM_SKILL_EXTERNAL_DIRS`.

## Context discipline and red-squigglies

Do not stuff the whole company into context. Use memory search, skills, docs, task trail, and tool search so agents fetch the right slice on demand. Prefer skills/scripts before MCP unless portability, auth, process lifetime, schema, transport, or a missing CLI requires MCP. For the operating model and warning hook, see **`docs/company-os/AGENT_CONTEXT_AND_RED_SQUIGGLIES.md`** and run **`bash scripts/agent-red-squigglies.sh`** after agent edits. Treat its output like red squigglies: feed the warning back into context at the moment of drift.

## Company OS — intelligence layer vs ledger

When working on **`hsm_console`**, Postgres Company OS, or DRIs: canonical graph and integration patterns are in **`docs/company-os/world-model-and-intelligence.md`**. For DRI / “composer vs ledger vs edge” alignment (external intelligence services, governance, escalation), see **`docs/company-os/intelligence-layer-dri-alignment.md`**. **One-command workspace + agent-chat:** **`docs/company-os/COMPANY_OS_AGENT_CHAT_LAUNCH.md`** (`bash scripts/company-os-up.sh` from repo root). **Operator voice input (FreeFlow):** **`config/FREEFLOW_COMPANY_OS.md`** — in-console mic + macOS [FreeFlow](https://github.com/zachlatta/freeflow) with Ollama cleanup and vocabulary export (`bash scripts/company-os-freeflow-vocab.sh`). **Paperclip-style operator overview (capabilities, Company OS, agent-chat):** **`docs/company-os/HSM_II_COMPANY_OS_OPERATOR_GUIDE.md`**. **Hosted handbook (build your own):** **`docs-site/`** — `cd docs-site && npm install && npm run dev` (see **`docs-site/README.md`**). **`sync-manifest.json`** + **`sync-docs.mjs`** mirror selected `docs/**/*.md` as VitePress pages under **`/guide/reference/…`** and identical plain files under **`/llm/*.md`** for LLM `GET`.

## Eval and meta-harness

Canonical guide: **`docs/EVAL_AND_META_HARNESS.md`** — `hsm-eval` vs `hsm_meta_harness` vs `hsm_outer_loop`, artifact paths, smoke recipes. Promoted **`HsmRunnerConfig`** / `best_config.json` applies to **eval binaries** until explicitly wired into the live agent runtime. **Sacred loop proof suite:** `bash scripts/company-os-sacred-loops.sh` (Postgres + five closed-loop tests). **Eval → RuntimePolicyDelta producer:** `scripts/meta-harness/company_os_promote_runtime_policy.py`. **Canonical product path:** `docs/company-os/CANONICAL_PRODUCT_PATH.md`.

**Live agent-chat harness (one command):** **`config/COMPANY_OS_HARNESS.md`** → **`bash scripts/company-os-harness.sh smoke`** (strict native-worker smoke on OpenRouter **`openai/gpt-oss-120b:free`**). **GEPA week-1 (3 failing tasks):** `gepa-optimize` then `gepa-smoke` → **`config/gepa-meta-harness-overrides.json`**. Harbor: **`bash scripts/company-os-harness.sh harbor`**.

## Agent OS program (long-horizon operating discipline)

Portable **file pack** for the “principal architect” protocol: operating summary, implementation contract, capability matrix, milestones, momentum queues, verification checklists, smoke script.

- **Start here:** `docs/agent-os-program/OPERATING_SUMMARY.md`
- **M1 smoke:** `bash scripts/agent-os-milestone1-smoke.sh` (requires `hsm_console` or `HSM_CONSOLE_URL`)

## Rust / Cargo (Cursor sandbox)

The agent terminal often sets `CARGO_TARGET_DIR` to a temp cache; combined with `zstd-sys` (from `mysql_async` → `mysql_common`), `std::fs::copy` in its build script can fail with **PermissionDenied** on macOS in restricted environments. **`bash scripts/cargo-reliable.sh <cargo args>`** resets the target dir to `./target` and, when Homebrew’s `zstd` + `pkg-config` are available, sets **`ZSTD_SYS_USE_PKG_CONFIG=1`** so the bundled zstd copy step is skipped. If builds still fail, run Cargo with **full permissions** (non-sandboxed) or install **`pkgconf`** and **`zstd`** (`brew install pkgconf zstd`).

## Execution discipline (team default)

Use these defaults for Company OS engineering work:

### Preflight (mandatory before every non-trivial task)

Before running a single tool or writing a single line, write this block — then act:

```
Goal:    [one sentence — measurable completion condition]
Risk 1:  [failure mode] → if this happens: [specific response]
Risk 2:  [failure mode] → if this happens: [specific response]
Risk 3:  [failure mode] → if this happens: [specific response]
Abort if: [one condition — when to stop and escalate]
```

Maximum 3 risks. Each risk needs a concrete if-then response, not a vague note. Store it in the task trail, then execute without further analysis.

For Company OS tasks: `company_update_task(notes="PREFLIGHT: goal=… risks=… abort=…")`.

**For high-risk tasks** (destructive, multi-system, expensive, hard to roll back) — add:
- `Rollback:` how to undo mid-execution failure
- `Confirmation gate:` call `company_task_requires_human` before any destructive action

> *The value is not the essay — it's the if-then. Implementation-intention research shows that specific cue-response plans improve initiation and persistence more than open-ended reflection. Cap the analysis, commit to the responses, execute.*

### Remaining defaults

- Plan first for non-trivial tasks (3+ steps, architecture, migrations): track plan in `tasks/todo.md`.
- Re-plan immediately when runtime evidence contradicts the current plan.
- Use subagents for focused exploration/analysis where parallelism helps.
- Do not mark complete without verification evidence (tests, logs, and behavior diff when relevant).
- Never state that external actions happened unless they were executed and evidenced in-session (for example PR creation, deployment, assignment, or release).
- After planning, execute the first concrete steps immediately when permissions allow; if blocked, report the blocker and the next runnable command.
- Prefer elegant minimal changes; avoid patch stacking when a cleaner approach is obvious.
- Treat bug reports as autonomous fix tasks: reproduce, gather evidence, fix, verify.
- After user corrections, capture the pattern and new guardrail in `tasks/lessons.md`.
