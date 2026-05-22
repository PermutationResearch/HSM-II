# Domain Rubric: System Prompts

Used with `eval_mode=domain:prompt`.

## Dimensions

### 1. Instruction clarity (0.0–0.25)
Can the model follow every instruction without ambiguity?

- 0.25 — Each instruction is atomic and unambiguous
- 0.10 — Some instructions have two valid interpretations
- 0.00 — Contradictory instructions or missing key guidance

### 2. Format specification (0.0–0.25)
Does the prompt specify the exact output format expected?

- 0.25 — Format is explicit: structure, field names, length, delimiters
- 0.10 — Format hinted but not specified
- 0.00 — No format guidance

### 3. Constraint completeness (0.0–0.25)
Are all edge cases and DON'Ts addressed?

- 0.25 — Explicit handling of: empty input, ambiguous input, out-of-scope requests
- 0.10 — Main case covered, edge cases omitted
- 0.00 — No constraints at all

### 4. Token efficiency (0.0–0.25)
Is the prompt as short as possible while preserving all constraints?

- 0.25 — No redundant sentences; no marketing language; no repetition
- 0.10 — Some padding, one or two redundant clauses
- 0.00 — Heavily redundant or padded
