---
name: llm-tool-skill-reasoning
description: Explains how chat models choose tools vs on-disk skills from name, description, and JSON schemas; Claude-style tool_use vs Hermes-style function calling; progressive disclosure in HSM-II (skills_list + skill_md_read); context/cache economics and batching tool turns. Use when authoring tools or SKILL.md files, debugging wrong tool picks, shrinking prompts, tuning agent cost/latency, or teaching operators why good descriptions matter.
license: MIT
compatibility: Applies to any OpenAI-style tools API, Anthropic tool_use, and HSM-II markdown skills catalog; model families differ in format tags, not in the underlying selection pressure.
metadata:
  category: agent-platform
  tags: "tools,function-calling,skills,progressive-disclosure,prompt-engineering,hermes,claude,hsm-ii,context-window,cache,prompt-caching,batch-tools"
---

# How models pick tools and skills

Modern agent stacks expose **capabilities** in context (tool definitions, skill summaries, sometimes memory). The model’s job each turn is roughly: **understand the user goal → see what is available → either answer in text or emit a structured tool/skill action → observe results → continue.** You usually do **not** need to say “call `grep`” or “load skill X” every time—**if** descriptions and schemas make the match obvious.

This note is **mechanism**, not mysticism: selection quality comes from **clear affordances in context** plus **training** on tool trajectories, not from hidden magic.

---

## Tools (functions): name, description, schema

Each tool entry typically includes:

- **Name** — stable identifier the runtime dispatches on.
- **Description** — natural language: what it does, edge cases, when *not* to use it.
- **Parameters schema** — JSON Schema (or equivalent): allowed arguments, types, required fields.

The model **semantically matches** the user request and prior turns to these strings and schemas, then outputs a **structured call** (e.g. Anthropic `tool_use`, OpenAI tool calls, Hermes-style tagged calls—format depends on the host). The **system executes** the tool and appends the result to context for the next step.

**Implications for authors**

- Vague descriptions → the model reaches for **generic** tools (`bash`, `read_file`) or the wrong specialist tool.
- Weak schemas → bad arguments, retries, and noisy loops.
- **Good** descriptions state **when to use**, **inputs/outputs**, and **failure behavior** in one tight paragraph.

---

## Skills (higher-level playbooks): progressive disclosure

**Agent Skills** (and Hermes-style markdown skills) bundle **instructions**, checklists, and sometimes `references/` assets. In HSM-II:

- The **catalog** (`skills_list`, slash `/skills`, prompt index) keeps **lightweight** rows: slug, short **description**, paths.
- The **full body** loads on demand via **`skill_md_read`** or `/skill <slug>` (see `docs/AGENT_SKILLS.md`).

That pattern is **progressive disclosure**: cheap index in context, **pay tokens only when** the model (or user) pulls the full `SKILL.md`.

**Why skills feel “automatic”**

- The **description** (and optional metadata) acts like a **tool description** for a *virtual* capability: “when the task looks like X, load this playbook.”
- The model **matches** user intent to those blurbs; if the blurb is wrong or generic, the skill is **skipped or misused**.

**Authoring rules of thumb**

- Put **trigger conditions** in the YAML **`description`** (first line agents see in lists): “Use when …” with concrete nouns (files, stacks, symptoms).
- Keep **`name`** aligned with the folder slug (Agent Skills validation in this repo).
- Put long templates in **`references/`** and point to them from the SKILL body.

---

## Hermes vs “Claude API” (same pressure, different wire format)

- **Claude-style APIs:** tools block + `tool_use` payloads; skills in products like Claude Code are the same **semantic index + full doc on invoke** idea.
- **Hermes / open models:** often trained for **function calling** with host-specific wrappers (XML/JSON tags, chat templates). The **selection problem** is the same: the model must map intent → **named** capability with **typed** arguments.

HSM-II does not replace model training; it **surfaces** skills and tools in a catalog the model can reason over, same as any other agent host.

---

## Computer use and vision loops

Vision “computer use” tools still follow the same loop: **screenshot + goal → proposed UI action → environment applies → new screenshot**. Tool choice is still driven by **descriptions** and **schemas** (e.g. click coordinates, keys). Poor action descriptions or missing guardrails produce brittle loops.

---

## Shared principles (checklist)

1. **Nothing off-menu:** If a capability is not in context (tools list, skill index, memory), the model cannot “discover” it.
2. **Implicit planning:** The model does internal matching (“which tool/skill fits?”). Your job is to make **options legible**.
3. **No per-turn naming required** once registered—**provided** descriptions and schemas are sharp.
4. **Too many tools/skills** increases confusion and token cost; **merge** or **tier** (core vs extended).
5. **Errors are signal:** A good agent loop surfaces tool errors; the model retries or switches path—**clear error strings** help.

---

## Context, cache, and “don’t boil the ocean in one turn”

**Reprompting discipline:** every agent turn usually **re-sends** (or re-hashes for cache) the **system prompt + tools + recent messages**. With **prompt caching**, you still pay for **cached prefix reads** on each request; without it, long context scales roughly with **attention over the full prefix** each time. So a **huge** static triangle of text + many tool rounds is the wrong shape: you think you “only added 2k new tokens,” but the **billable or compute-heavy work** can track **turns × (prefix + tools + history)**.

**Heuristics**

- **Push small work out of the main loop:** run deterministic steps in the host (formatters, diff stats, cheap grep, file listing) and pass **compressed summaries** back, instead of five separate LLM tool hops over the same giant file.
- **Merge tool calls** when the API allows **parallel** or **multi-step** batches, or when one host tool can return a structured bundle (e.g. one `read` with line ranges instead of five micro-reads).
- **Shrink the static prefix:** shorter tool schemas, fewer redundant skills in catalog, move long playbooks to **`skill_md_read`** / references instead of pasting them every turn.
- **Watch tool count × context:** e.g. **~100k context + 5 tool rounds** is not “+2k tokens” in cost or latency—it is **five full passes** over the stacked conversation unless the provider’s cache model saves you—and even then, cache **read** fees and rate limits bite.

Keep **one clear objective per turn** where possible: gather → act → verify, with **narrow** evidence in context.

---

## HSM-II specifics

- Scan roots: `<HSMII_HOME>/skills` and **`HSM_SKILL_EXTERNAL_DIRS`** (comma-separated); see `docs/AGENT_SKILLS.md`.
- Strict catalog: **`HSM_AGENT_SKILLS_STRICT=1`** drops invalid front matter instead of warning.
- Repo skills ship under **`skills/<slug>/SKILL.md`**; `scripts/company-os-up.sh` prepends `<repo>/skills` when starting the Company OS stack from this repository.

When debugging “wrong tool” bugs in this codebase, inspect **both** the tool registry strings and the **skill summaries** the model saw that turn—not only the user message.
