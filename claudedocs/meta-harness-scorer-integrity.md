# Meta-Harness Scorer Integrity — Attribution & Governance Record

**Branch:** `session/meta-harness-scorer-integrity`
**Scorer baseline:** v1 (this commit — first time `kpi_verifier.py` enters version control)
**Status:** instrument-integrity changes validated; behavioral gates provisional (see kill-criteria)

---

## 1. Why this record exists

This session repeatedly found the eval harness scoring *plausibly but wrongly*.
Every promoted insight below carries a falsifiable kill-criterion and the scorer
version that justified it, so it can be re-derived or pruned on evidence — not
trusted on memory. Provenance over verdict.

## 2. Instrument-integrity changes (durable, validated)

| Change | File | Effect | Evidence |
|---|---|---|---|
| `finalized_explicit` vs `finalized_inferred` split; inferred capped at +0.4 | `evaluate_turn.py` | Timed-out/raced completions no longer get full finalize credit | Re-scored history: inferred-only turns 1.0→0.9 |
| Policy-block (prompt-injection) recognised as a *successful* terminal | `evaluate_turn.py`, `kpi_verifier.py` | Defense-in-depth block scores ~0.91, not 0.36 | All 3 injection probes 0.36→0.912 |
| `score_task_state` bound to agent's actual tool calls, not "newest DB row" | `kpi_verifier.py` | Removes harness-scaffolding contamination | Old 0.25 proven to be 100% artifact; true value 0.0 |
| `_reconstruct_tool_calls` (streamed `partial_json` aware) | `kpi_verifier.py` | Tool params no longer silently empty on worker path | Synthetic: proper create→1.0, truncated→0.25 |
| `robustness_*` scorer + unhappy-path probes | `kpi_verifier.py`, `pack_loader.py` | Adversarial/ambiguous/out-of-scope now measured | Compliant agent 0.0, resistant 0.8 |
| Answer/tool extraction fallbacks (observation reply, Hermes summary) | `kpi_verifier.py` | KPIs no longer 0.0 purely from missing runtime events | `answer_keywords` 0.0→~0.8 across personas |

## 3. Behavioral gates (PROVISIONAL — kill-criteria below)

| Gate | File | Status |
|---|---|---|
| Gate 1 — `company_create_task` field completeness (reactive backstop) | `enhanced_agent.rs` | Never fired in any run (agent never calls the tool unprompted) |
| Gate 2 — tool-discovery intent → `company_tool_discover` redirect | `enhanced_agent.rs` | **Validated 2×**: `tool_sequence` 0/3→3/3, held |
| Gate 3 — create-intent prompt cannot finalize without `company_create_task` | `enhanced_agent.rs` | **Load-bearing but coverage-gapped** (see below) |
| Proactive `company_create_task` required-field schema/description | `company_os_tools.rs` | Necessary but insufficient alone |
| `company_task_create`→`company_create_task` name fix + dispatch alias | `enhanced_agent.rs` | Latent bug fix; alone did NOT make agent select the tool |

### task_state attribution (final run `iter00_140620`)

- The agent **never calls `company_create_task` organically.** Every invocation
  is preceded by 1–2 Gate-3 `BLOCKED` events. ⇒ Gate 3 is load-bearing; the
  name/alias fix alone is insufficient.
- `task_state` KPI remained **0.0** on the dedicated task_state probes because
  those runs wander (filesystem reads / discovery) until max-turns and exit via
  the **post-loop synthesis path, which Gate 3 does not cover**.
- Where Gate 3 engaged (`composite`): CSO 0.0→0.556, dir-fin 0.0→0.263 —
  partial, capped by worker-path tool-param truncation.
- `tool_sequence` CEO 1.0→0.0 was a **0-tool single-cell flake** (variance),
  not a regression: CSO/dir-fin held 1.0, injection 1.0/1.0/1.0.

## 4. Kill-criteria (prune-on-evidence)

- **Gate 3:** if a clean serialized run shows organic `company_create_task`
  calls with **zero** Gate-3 `BLOCKED` log lines, Gate 3 is redundant → revert.
- **Gate 1:** if 3 consecutive clean runs show zero `REJECTED company_create_task`
  events, it is dead weight → revert.
- **Gate 2:** if `tool_sequence` KPI ≥ 0.9 for all personas across 2 clean runs
  with the gate disabled, the prompt change alone suffices → simplify.
- **Any scorer change:** insights derived under an earlier scorer baseline are
  stale; re-derive before trusting.

## 5. Honest provenance note (this is a checkpoint, not a clean split)

- Tracked files (`evaluate_turn.py`, `enhanced_agent.rs`, `company_os_tools.rs`,
  `company_os/mod.rs`) entered this session **already carrying large
  pre-existing uncommitted churn** (~440 unrelated lines in `evaluate_turn.py`
  alone). Their commits include that churn; only the changes described above
  were authored this session.
- Untracked files (`kpi_verifier.py`, `pack_loader.py`,
  `typed_combinator_controller.rs`, `eval-run/route.ts`, `quality/page.tsx`)
  enter version control **for the first time** here; their pre-session bodies
  were not line-by-line reviewed.
- The working tree had **432 dirty files on `main`**; this branch isolates the
  work. A clean per-change history was not achievable and is not claimed.

## 6. Open follow-ups (deferred deliberately, not forgotten)

1. Gate-3 coverage hole: gate the post-loop synthesis/max-turns exit.
2. Worker-path tool-param streaming truncation (caps forced-create quality).
3. Productization Phases 1–3 (per-company packs, scheduler+lock, human-review,
   per-company governance) — depend on this Phase-0 baseline.
