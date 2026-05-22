---
name: research-experiment-loop
description: Run a researcher-style collaboration with an agent—from ideation and literature review through a locked experiment spec, data and artifact pipelines, experiment launch, and an active monitoring loop (logs, profiling, metrics, debugging, code fixes, merge requests, smoke tests). Use for ML/MLops experiments, eval harness work, and reproducible research loops in this repo.
license: MIT
compatibility: Uses repo tools (Rust cargo, scripts), optional GPUs/clusters, API keys for LLMs and paper search. Requires human gates for merge/push and production-impacting changes unless explicitly delegated.
metadata:
  category: research
  tags: "experiments,literature-review,reproducibility,eval,hsm-eval,monitoring,mlops,debugging,smoke-tests"
  related-skills: "predict-rlm,hermes-main/research/arxiv,hermes-main/mlops/evaluation/weights-and-biases"
---

# Research experiment loop (researcher + agent)

This skill describes an **end-to-end collaboration pattern**: a researcher starts from an experimental idea; the agent helps **shape the idea**, **survey literature**, **hold the line on a written experiment spec**, **wire data and artifacts**, **launch runs**, and during execution runs a **tight monitoring loop**—logs, profiling, metric analysis, targeted debugging, small code fixes, merge requests, and smoke tests—surfacing **subtle but high-leverage** config or code changes.

It is **not** a single tool: it is an **operating protocol** you follow with whatever tools the host gives you (`bash`, `read_file`, `grep`, git, CI, cluster CLIs, `hsm-eval`, notebooks, etc.).

---

## When to use

- You are designing or running **measurable** experiments (training, eval suites, ablations, harness tuning).
- You want **traceability**: spec → commands → artifacts → conclusion.
- You want the agent to **propose** fixes and config diffs but you (or policy) **approve** merges and risky actions.

## When not to use

- One-off questions with no run artifact or success criterion.
- Production incidents (use incident playbooks instead).
- Tasks that skip **reproducibility** (no spec, no versioned commands) unless the user explicitly accepts scratch mode.

---

## Repo anchors (HSM-II)

Point the researcher (and the agent) at these **canonical** locations:

| Topic | Where |
|--------|--------|
| Eval vs meta-harness vs outer loop | `docs/EVAL_AND_META_HARNESS.md` |
| Agent OS milestone smoke | `docs/agent-os-program/OPERATING_SUMMARY.md`, `bash scripts/agent-os-milestone1-smoke.sh` |
| Execution discipline / todos | `tasks/todo.md`, `AGENTS.md` |
| Company OS intelligence vs ledger | `docs/company-os/world-model-and-intelligence.md` |

Treat promoted harness JSON (**`best_config.json`**, `config/hsm_harness.default.json`) as **eval-side artifacts** unless the user has explicitly wired them into a live runtime—see the eval doc’s “promoted config vs production runtime” section.

---

## Phase A — Ideation and literature (interactive)

**Goals:** sharpen the question, falsifiable hypotheses, and baselines before any heavy compute.

1. **Restate** the idea in one paragraph: claim, scope, non-goals, and what would **refute** it.
2. **Literature and prior art:** survey papers, posts, and **in-repo** prior art (`grep`, `codebase_search`, changelog, old `runs/`). If the workspace has an arXiv or web-research skill, use it; otherwise use approved search/fetch tools only.
3. **Feasibility:** data availability, compute budget, time horizon, ethics/safety (PII, dual-use).
4. **Deliverable:** a short **research memo** (markdown) the user can approve—**no** locked spec yet.

Check in with the user before locking Phase B.

---

## Phase B — Experiment spec (frozen interface)

**Goals:** one document that any teammate (or future you) can re-run.

Write or update a **single source of truth** (pick a path the user agrees on), for example:

- `experiments/<id>/SPEC.md` — human narrative + commands
- `experiments/<id>/spec.yaml` or `manifest.json` — machine-readable knobs (seeds, model IDs, paths)

The spec must include at minimum:

- **Objective** and **primary metrics** (with direction: higher/lower is better).
- **Datasets / splits** (or generation script + version/hash).
- **Environment**: OS, language versions, key package pins, hardware assumptions.
- **Procedure**: exact commands or entrypoints (e.g. `cargo run --bin hsm-eval -- …`, training CLI).
- **Artifacts**: where logs, checkpoints, tables, and plots land (`runs/`, `experiments/<id>/artifacts/`, W&B project, etc.).
- **Stop conditions**: wall time, step cap, early stopping, statistical threshold.
- **Risks**: known flaky steps and how to detect them.

**Gate:** user (or PI) explicitly approves the spec. After approval, treat changes as **spec revisions** (version bump + short changelog entry).

Optional template bullets: `skill_resource_read` with `slug` `research-experiment-loop`, `relative_path` `references/EXPERIMENT_SPEC_CHECKLIST.md`.

---

## Phase C — Pipelines, artifacts, launch

**Goals:** reproducible inputs and a clean launch trail.

1. **Data pipeline:** ingest → validate → version (hash, DVC, or documented snapshot path). Fail fast on schema drift.
2. **Code path:** branch or fork policy; keep the diff **small** and tied to spec sections.
3. **Pre-flight smoke:** minimal command that proves the stack (imports, one batch, one eval row). Prefer existing repo smoke scripts when they apply.
4. **Launch:** run the spec commands; capture **command line**, **git SHA**, **env** (redact secrets), and **start timestamp** in the run directory or run index.

For HSM-II eval workflows, align command lines and artifact layout with `docs/EVAL_AND_META_HARNESS.md` (e.g. `hsm-eval` artifacts under `--artifacts`, meta-harness `runs/run_*`, outer-loop index if used).

---

## Phase D — Active monitoring loop (during experiments)

**Goals:** shorten the “silent failure” window; turn telemetry into **small, reviewable** changes.

Run a **repeatable loop** (every N minutes or after each checkpoint), adapted to job type:

1. **Heartbeat:** process alive? GPU/CPU utilization sane? queue depth?
2. **Logs:** tail structured logs; classify errors (OOM, NaN, timeout, assertion, infra).
3. **Metrics:** loss curves, eval accuracy, latency, cost; compare to spec expectations and prior runs.
4. **Profiling (when warranted):** hot spots, dataloader stalls, eval bottlenecks—one hypothesis per pass.
5. **Debug:** smallest repro; bisect recent changes; add **temporary** diagnostics only with a plan to remove or gate them.
6. **Fixes:** prefer **config** and **one-function** edits over wide refactors unless the spec is revised.
7. **Merge requests:** one MR per coherent fix; description ties to spec section + observed symptom + verification.
8. **Smoke / regression:** re-run the minimal smoke from Phase C plus any spec-mandated checks.

**Subtle-but-key changes:** explicitly list what moved (learning rate schedule, eval frequency, tokenizer setting, harness threshold, seed handling, batch norm mode, etc.) and **why** evidence supports it—avoid “vibes-based” tuning without metric linkage.

---

## Governance and safety

- **No merge/push** to protected branches without user confirmation unless the session policy says otherwise.
- **Secrets:** never commit keys; use env and secret managers; scrub logs before sharing.
- **Compute:** do not scale clusters or spend budget silently—confirm caps.
- **Human in the loop** for IRB-sensitive data, destructive migrations, or production deploys.

---

## Verification (definition of done)

A loop is “working” when:

- The **approved spec** matches what was actually run (commands + SHA + artifact paths).
- **Primary metrics** are recorded and interpretable.
- **Failures** produced a timestamped log excerpt and either a fix MR or a documented “blocked” state.
- A **smoke** path still passes on the post-change tree (or the user accepted the breakage with a revised spec).

---

## Handoff to other skills

- **Deep document/code reasoning with sandboxed code:** `predict-rlm` (slug `predict-rlm`).
- **Paper discovery:** Hermes `arxiv` skill or your host’s research tools, subject to policy.

Use `skills_list` / `skill_md_read` to load companion skills from the catalog.
