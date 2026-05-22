# ARCHITECTURE — gepa-optimize-anything

## Design decisions

### Why two paths (local vs remote)?

The local path (`run_local.py` → `OptimizationSession` in Rust) is zero-cost, runs entirely
on Ollama, and is appropriate for iterative skill tuning during development. The remote path
(`run_remote.py` → GEPA Python API) is higher-quality (uses the full GEPA ICLR 2026 model
+ multi-objective Pareto frontier search) but costs API credits. The skill picks local by
default; remote is opt-in via `GEPA_API_KEY`.

### Why Python wrappers over calling Rust directly?

The `OptimizationSession::run()` method in `src/optimize_anything/mod.rs` emits progress
via a `tokio::sync::broadcast::Sender<String>` — a streaming async channel. Python scripts
are the right layer to drive this from the agent (via subprocess or the `/api/` HTTP route
from `hsm_console`) and to format results for Company OS memory ingest. The Rust layer is
the hot inner loop; Python is the orchestration shell.

### ASI: Actionable Side Information

Each evaluation returns structured feedback (`SCORE`, `FEEDBACK`, `SHARPENED`). The feedback
is stored in the candidate's `ASI.text` field and fed back to the mutator as explicit guidance.
This is the key mechanism that makes GEPA "reflective": each iteration knows *why* the last
candidate was weak, not just *that* it was weak. The mutator is not guessing randomly — it
is directed by the judge's feedback.

### Elitism + Pareto pruning

Survivors are selected by score rank (elitism). For `multi_task` and `generalization` modes,
crossover is added to combine the best traits of the top two candidates. The pruning rule
(`truncate(population * 2)`) ensures the pool doesn't explode but keeps enough diversity
that the optimizer doesn't collapse to a single local minimum.

### Memory compound loop

Every successful run stores the winner in Company OS memory tagged `gepa_run`. On the *next*
run for the same artifact (identified by source label), the skill queries memory for the
best known prior candidate and uses it as the warm-start seed. This means the optimizer gets
cheaper over time — later runs start closer to the optimum and require fewer iterations.

### Self-improvement via CASS

When `persist=skill` or `persist=both`, the winning SKILL.md variant is written to
`_proposals/`. The CASS (Contextual Autonomous Skill Synthesis) subsystem in HSM-II
monitors `_proposals/` and surfaces these for review via the normal skill promotion gate
(`store_promotion.rs`). The improvement does not become canonical until a human (or the
Directrice in Company OS) approves it. This is the approval gate for AI self-modification.

## Extension points

### Multi-objective Pareto frontier (future)

`OptimizationMode::MultiTask` already enables crossover. The next step is to add explicit
multi-objective scoring: instead of a single `score: f64`, use `scores: Vec<(name, value)>`
and maintain a Pareto front (non-dominated set) as the elite pool. The eval function would
return vectors and the pruning step would replace elitism with Pareto dominance checking.

### Domain-specific mutation operators (future)

Currently, mutation is generic ("improve this artifact"). For SKILL.md files, structured
mutations would be more efficient: "add two trigger patterns", "rewrite Phase 3 more
imperatively", "tighten the output contract". These can be added as named mutation
strategies in `run_local.py::_mutate()` controlled by `eval_mode`.

### Population persistence across sessions (future)

Currently each session starts fresh (or warm-starts from the best prior winner). Full
population persistence — restoring all candidates from the previous run — would make
optimization feel more like continuous evolution than discrete runs. This requires storing
the full lineage in Company OS memory and restoring it at session start.
