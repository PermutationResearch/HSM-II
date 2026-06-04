---
name: tool-design
description: >-
  Design and harden HSM-II Company OS tools and skill/tool schemas: company_* names,
  JSON arguments, schema_catalog tools, actionable errors, batching, partial success,
  and skill descriptions that trigger the right capability. Use when adding or
  revising agent tools, tool registry entries, or SKILL.md descriptions.
license: MIT
compatibility: HSM-II tool registry, Company OS tools, Agent Skills catalog, and schema_catalog.
metadata:
  category: agent-platform
  tags: "tool-design,company-tools,json-schema,skill-description,schema-catalog,tool-errors,batching"
  related-skills: "llm-tool-skill-reasoning,harness-engineering"
---

# Tool Design

Use this when a model should reliably pick and call a Company OS tool or skill.

## When to Use

- Adding a new `company_*` tool or changing an existing schema.
- Tool calls fail because names, descriptions, required fields, or errors are ambiguous.
- A skill is skipped, overused, or confused with a nearby tool.
- New schema/catalog capability needs model-facing affordances.

## Procedure

1. Choose the capability boundary:
   - Prefer existing `company_*` tools and `company_tools_batch` before adding a new primitive.
   - Use `company_schema_*` for database structure and read-only SQL; use memory tools for ingested docs.
   - Keep mutating operations behind explicit verbs and required IDs.
2. Name and describe for selection:
   - Tool name: stable verb-noun (`company_memory_search`, `company_update_task`).
   - Description: one tight paragraph with when to use, required inputs, output shape, and failure behavior.
   - Skill YAML `description`: include concrete trigger nouns and "Use when ..." language.
3. Make schemas hard to misuse:
   - Required fields for identity and mutation.
   - Bounded enums, limits, and safe defaults.
   - Separate optional filters from required command intent.
4. Make errors actionable:
   - Include tool name, missing/invalid field, and the exact retry shape.
   - For partial success, return structured JSON with per-item status.
   - Avoid vague "failed" messages that force another discovery loop.
5. Batch deliberately:
   - Use `company_tools_batch` for independent calls where the model would otherwise burn tool rounds.
   - Keep batch errors per call so a single miss does not hide useful results.
6. Update local docs when the operator surface changes:
   - `docs/company-os/schema-catalog-agent-tools.md`
   - `docs/AGENT_SKILLS.md`
   - Relevant route or harness contract docs.

## Pitfalls

- Tool descriptions that say what the implementation does but not when the model should use it.
- Huge schemas that bury required fields.
- Returning human prose when the next tool step needs structured data.
- Adding a new tool for a capability already covered by catalog, memory, or batch tools.
- Changing the tool contract without updating the meta-harness scorer or fixtures that depend on it.

## Verification

- Unit-test argument validation and at least one failure string.
- Run the smallest tool-registry or Company OS route test that covers the tool.
- For model-facing changes, add or replay a prompt that should pick the tool and confirm `tool_calls > 0`.
- Check `skills_list` / `skill_md_read` output when skill descriptions are part of the change.
