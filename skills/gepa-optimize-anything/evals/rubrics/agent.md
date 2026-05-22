# Domain Rubric: Agent AGENTS.md Files

Used with `eval_mode=domain:agent`.

## Dimensions

### 1. Persona distinctness (0.0–0.25)
Is the agent's voice and expertise unmistakably different from a generic assistant?

- 0.25 — Specific domain expertise, distinctive decision-making style
- 0.10 — Generic "helpful assistant" with domain label
- 0.00 — Indistinguishable from default

### 2. Rule precision (0.0–0.25)
Are DO/DON'T rules expressed as IF/THEN conditions with clear triggers?

- 0.25 — All rules are `IF <condition>: DO/DON'T <action>` with specific thresholds
- 0.10 — Some rules are vague ("be careful with X")
- 0.00 — No rules, or all rules are vague

### 3. Escalation completeness (0.0–0.25)
Are all approval gates, escalation paths, and out-of-scope conditions named?

- 0.25 — Every action above a risk threshold has a named approval gate
- 0.10 — Some gates defined, others implied
- 0.00 — No escalation logic

### 4. Skills linkage (0.0–0.25)
Do the assigned skills in frontmatter match the agent's responsibilities?

- 0.25 — Every responsibility has a corresponding skill; no skill is assigned that
  doesn't match the agent's domain
- 0.10 — Partial overlap
- 0.00 — Skills list is empty or entirely wrong
