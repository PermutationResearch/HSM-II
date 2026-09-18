---
name: gepa-optimize-anything
description: >
  Runs GEPA Genetic-Pareto reflective evolutionary optimization on any text artifact: prompts,
  SKILL.md files, agent architectures, code, configs, SVGs, workflows. Give it a seed artifact,
  an objective, and an evaluation function — it iteratively mutates, reflects, and evolves toward
  the Pareto frontier via the local OptimizationSession (Rust) or the GEPA Python API.
  Use when asked to "optimize this skill", "run GEPA on my prompt", "evolve this agent config",
  "make this SKILL.md better", "/gepa optimize", or "self-improve this workflow".
license: MIT
compatibility: HSM-II — requires Ollama running (local path) or GEPA_API_KEY (remote path)
metadata:
  category: meta-agent
  tags: "gepa,optimize_anything,evolutionary,pareto,skill-improvement,prompt-optimization,self-improving,ICLR2026"
  version: "0.1.0"
  triggers:
    - "optimize this skill"
    - "run GEPA on"
    - "evolve this"
    - "optimize_anything"
    - "/gepa optimize"
    - "make this SKILL.md better"
    - "self-improve this"
    - "gepa optimize"
    - "find a better version of"
    - "improve this prompt"
    - "optimize this config"
---

# GEPA Optimize Anything

**Turns any one-off improvement into a permanent, tested, load-on-demand skill.**

GEPA (ICLR 2026 Oral) is a reflective evolutionary optimizer. Its `optimize_anything` API
accepts any text artifact and a scoring function, then iterates: mutate → evaluate (LLM judge
+ optional keyword/domain evals) → reflect (ASI: Actionable Side Information) → select survivors
(elitism + Pareto pruning) → repeat until early-stopping or Pareto-stable.

This skill wires that loop into HSM-II:
- **Local fast path** — `src/optimize_anything/OptimizationSession` (Rust + Ollama, zero API cost)
- **Remote high-quality path** — GEPA Python API (gepa-ai.github.io, requires `GEPA_API_KEY`)
- **Compound memory** — every run is ingested into Company OS memory (`gepa_run`) so future runs
  start from the best known version, not from scratch
- **CASS integration** — after a successful run on a SKILL.md, the winning variant is proposed
  back to the skills catalog via CASS (skill learning), making the improvement permanent

## Company OS plugin contract

GEPA ships an installable `hsm.optimizer.gepa` extension manifest. Its host-facing capability is
provider-neutral:

```text
optimize(artifact, objective, evaluator, constraints)
  -> candidates + pareto_front + lineage + receipts + recommendation
```

The canonical endpoint is
`POST /api/company/companies/{company_id}/optimizers/gepa/optimize`. The wire schemas are
`hsm.optimizer.optimize_request.v1`, `hsm.optimizer.optimize_response.v1`, and
`hsm.optimizer.receipt.v1`. DSPy metrics belong in the evaluator adapter; GEPA remains the search
strategy. A successful run proposes a candidate but never promotes or overwrites the source
artifact by itself.

See `extension.manifest.json` for capabilities, permissions, lifecycle, and governance metadata.
The manifest is not auto-installed: tenant staging/activation remains an explicit extension-registry
operation, while the built-in `radars` family owns the optional service adapter.

---

## Input contract

| Field | Required | Description |
|---|---|---|
| `artifact` | ✅ | The text to optimize. Paste inline or reference a file path / skill slug. |
| `objective` | ✅ | What "better" means in natural language: "be more specific and trigger correctly", "reduce token count while preserving accuracy", etc. |
| `eval_mode` | optional | `llm_judge` (default) \| `keyword` \| `multi_objective` \| `domain:{rubric}` |
| `mode` | optional | `single_task` (default) \| `multi_task` \| `generalization` |
| `max_iter` | optional | Max optimization iterations (default: 10, remote max: 50) |
| `population` | optional | Candidate pool size (default: 5) |
| `persist` | optional | `memory` \| `skill` \| `both` \| `none` (default: `memory`) |

## Output contract

```
gepa_run_{session_id}/
  best_artifact.txt        — winning text after optimization
  lineage.json             — full generation tree: id, score, ASI, parents
  run_summary.md           — human-readable: objective, iterations, score delta, winner
  eval_receipts/           — one receipt per iteration (score, feedback, sharpened)
```

---

## Phases

### Phase 1 — Intake and setup (< 5s)

1. Parse the `artifact` input: inline text, `file:path`, `skill:slug`, `memory:{artifact_id}`.
2. Resolve the `objective` — if not given, derive it from the artifact type:
   - SKILL.md → "improve trigger coverage and phase clarity"
   - Prompt → "increase specificity and reduce ambiguity"
   - Code → "improve correctness and reduce complexity"
   - Config → "ensure all required fields are present and valid"
3. Detect runtime path:
   - `GEPA_API_KEY` set → prefer remote path for high-stakes runs
   - Ollama reachable → local path (default)
   - Neither → abort with setup instructions
4. Check Company OS memory for prior runs on this artifact:
   - If found, load the best prior candidate as the seed (warm start)
   - Log: "Warm start from prior run {id}, seed score {score}"

### Phase 2 — Optimization loop

**Local path** (`scripts/run_local.py` → `OptimizationSession.run()`):
```
for iter in 1..max_iter:
    parents = top_k(candidates, k=population//2)
    offspring = [mutate(p, feedback=p.asi) for p in parents]
    if mode != SingleTask and |parents| >= 2:
        offspring += [crossover(parents[0], parents[1])]
    for c in offspring:
        c.score, c.asi = evaluate(c, objective, eval_mode)
        c.asi.sharpened → replace c if score improves
    candidates = top_n(candidates + offspring, n=population*2)
    if no_improvement_streak >= patience: early_stop
```

**Remote path** (`scripts/run_remote.py` → GEPA API):
```python
from gepa import optimize_anything
result = optimize_anything(
    artifact=seed,
    objective=objective,
    eval_fn=build_eval_fn(eval_mode),
    max_iter=max_iter,
    mode=mode,
)
```

Both paths emit progress JSON on stdout:
`{"iter":N, "best":0.87, "improved":true, "feedback":"..."}`

### Phase 3 — Reflection and ASI synthesis

After the loop, the skill synthesizes the full ASI trail into a reflection report:
- What changed most across generations?
- Which mutations consistently improved score?
- Which dimensions still have room to improve?

This reflection is stored as `run_summary.md` and ingested into memory.

### Phase 4 — Persist results

Based on `persist` flag:

**`memory` (default)**:
- Ingest `best_artifact.txt` + `run_summary.md` + `lineage.json` into Company OS memory
- Tags: `gepa_run`, `artifact_type:{type}`, `session:{id}`
- Temporal field: `run_date` (for recency weighting in future retrieval)
- Link to prior run if warm-started (graph edge: `supersedes`)

**`skill`** (only for SKILL.md artifacts):
- Propose the winning variant to the CASS skill catalog as a `_proposals/` entry
- Format: `skills/{slug}/_proposals/{timestamp}-gepa-optimized.SKILL.md`
- This goes through the normal skill promotion gate before it's canonical

**`both`**: do both.

### Phase 5 — Report to operator

```
## GEPA Optimization Complete ✅

**Session:** {session_id}
**Artifact:** {artifact_summary}
**Objective:** {objective}
**Path:** local (Ollama {model}) | remote (GEPA API)

### Score trajectory
Seed → {seed_score:.2f}  →  ...  →  Best: {best_score:.2f}  (+{delta:.2f})

### Winner preview
{first_200_chars_of_best}...

### What improved
{asi_synthesis_bullets}

### Persisted to
- Memory: {artifact_id}
- Skill proposal: {proposal_path or "N/A"}

Run `skill_md_read gepa-optimize-anything/receipts/{session_id}` for full lineage.
```

---

## Eval modes

### `llm_judge` (default)
LLM-as-judge rubric (see `evals/rubric.md`). Scores on:
- Specificity (0–0.25)
- Correctness (0–0.25)
- Trigger coverage / objective alignment (0–0.25)
- Conciseness (0–0.25)

### `keyword`
Fast heuristic: presence/absence of required terms. Use for config validation or schema checks.

### `multi_objective`
Pareto front across ≥2 metrics (e.g. quality × cost, specificity × brevity). Survivors are
Pareto-non-dominated. Uses `OptimizationMode::MultiTask` internally.

### `domain:{rubric}`
Load a domain-specific rubric from `evals/rubrics/{rubric}.md`. Built-in domains:
- `domain:skill` — for SKILL.md files
- `domain:prompt` — for system prompts
- `domain:code` — for code snippets
- `domain:config` — for TOML/YAML/JSON configs
- `domain:agent` — for agent AGENTS.md files

---

## Resolver triggers

The model picks this skill when the user says any of:

| Trigger pattern | Example |
|---|---|
| `/gepa optimize <artifact>` | `/gepa optimize skills/my-skill/SKILL.md` |
| `optimize this [skill/prompt/config/agent]` | "optimize this SKILL.md" |
| `run GEPA on ...` | "run GEPA on my morning briefing prompt" |
| `evolve this ...` | "evolve this agent architecture" |
| `make [this/my] ... better [using GEPA]` | "make this prompt better" |
| `self-improve this workflow` | |
| `find a better version of ...` | |
| `gepa [optimize/run/evolve]` | |

---

## Self-optimization demo

The skill can optimize itself. Run:
```
/gepa optimize skills/gepa-optimize-anything/SKILL.md --objective "improve trigger coverage and phase descriptions"
```

The winning variant is proposed back as a `_proposals/` entry. This is the bootstrap: the first
time you run it, the skill improves itself and the improvement becomes permanent after review.

---

## References

- `scripts/run_local.py` — local path wrapper (Rust binary + Ollama)
- `scripts/run_remote.py` — GEPA Python API wrapper
- `scripts/artifact_io.py` — parse `file:`, `skill:`, `memory:` artifact references
- `evals/rubric.md` — default multi-dimensional LLM judge rubric
- `evals/rubrics/` — domain-specific rubrics
- `tests/unit_tests.rs` — Rust unit tests for OptimizationSession
- `tests/integration_test.py` — end-to-end test with receipts
- `receipts/` — receipts from past runs (auto-populated)
- `ARCHITECTURE.md` — design decisions and the Pareto/multi-objective extension plan
