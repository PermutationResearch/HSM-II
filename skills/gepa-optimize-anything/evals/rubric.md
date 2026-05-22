# GEPA Default Evaluation Rubric

Used by `LlmJudgeEvaluator` and the local `_evaluate()` function in `run_local.py`.
The LLM judge scores each dimension 0.0–0.25; total score = sum (0.0–1.0).

---

## Scoring dimensions

### 1. Specificity (0.0–0.25)
Does the artifact make concrete, verifiable claims?

- 0.00 — Entirely vague ("improve quality", "be better", "handle edge cases")
- 0.10 — Some specific terms but hedged with vague qualifiers
- 0.20 — Mostly concrete, a few vague phrases remain
- 0.25 — Every claim is falsifiable, measurable, or precisely defined

### 2. Correctness (0.0–0.25)
Is the content factually or structurally sound?

- 0.00 — Contains clear errors, contradictions, or missing required elements
- 0.10 — Minor errors, structure roughly correct
- 0.20 — Correct with small gaps or omissions
- 0.25 — Fully correct, complete, no contradictions

### 3. Objective alignment (0.0–0.25)
Does the artifact do what the optimization objective asks?

- 0.00 — Ignores the objective entirely
- 0.10 — Addresses the objective partially
- 0.20 — Mostly aligned, minor drift
- 0.25 — Precisely satisfies the stated objective

### 4. Conciseness (0.0–0.25)
Is the artifact as short as it can be without losing essential content?

- 0.00 — Heavily redundant, padding, or boilerplate
- 0.10 — Some redundancy
- 0.20 — Mostly tight, occasional repetition
- 0.25 — Every sentence earns its place

---

## LLM judge system prompt template

```
You are a strict quality judge scoring text artifacts.

Score the artifact across these four dimensions (each 0.0–0.25):
1. Specificity: Are claims concrete and falsifiable?
2. Correctness: Is the content structurally and factually sound?
3. Objective alignment: Does it satisfy the stated objective?
4. Conciseness: Is every part necessary?

Objective: {objective}

Artifact:
```
{artifact}
```

Reply ONLY in this format:
SPECIFICITY: <float>
CORRECTNESS: <float>
ALIGNMENT: <float>
CONCISENESS: <float>
SCORE: <sum, 0.0-1.0>
FEEDBACK: <one-line summary of the main gap>
SHARPENED: <improved version if SCORE < 0.8, else NONE>
```

---

## Notes for evaluator implementors

- Parse `SCORE:` line for the aggregate score.
- Parse `SHARPENED:` for the self-corrected version (use it as the next seed if score improves).
- Parse `FEEDBACK:` for the ASI text (guides the next mutation).
- The four sub-scores are for diagnostic visibility only; the optimizer uses `SCORE`.
- If the LLM does not follow the format, default to `score = 0.5, feedback = "parse error"`.
