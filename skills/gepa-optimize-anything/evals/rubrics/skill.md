# Domain Rubric: SKILL.md Files

Supplement to the default rubric. Used with `eval_mode=domain:skill`.

## Additional scoring dimensions (replaces Conciseness for this domain)

### 4. Trigger coverage (0.0–0.25)
Would an agent reliably select this skill based on the `description` field?

- 0.00 — Description is so generic any task would or wouldn't match
- 0.10 — Covers one trigger pattern; misses 3+ obvious activation patterns
- 0.20 — Covers most triggers; one pattern ambiguous
- 0.25 — Natural language patterns in metadata `triggers:` + description cover all realistic
  invocations; a model reading just the catalog summary would route correctly

### Checklist for SKILL.md quality (add to FEEDBACK if any fail)

- [ ] `name` is a unique slug matching the folder name
- [ ] `description` starts with a verb and contains "Use when" or equivalent trigger clause
- [ ] `metadata.triggers` lists ≥3 natural language patterns
- [ ] Input contract: all required inputs named with types
- [ ] Output contract: format described, not just "returns something"
- [ ] Phases are numbered and imperative ("1. Do X", not "1. X happens")
- [ ] References section links to all supporting scripts and rubrics
- [ ] No placeholder text (TODO, TBD, FIXME)
- [ ] No inline code that should be in a script file
