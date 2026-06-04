# Ax + Claude harness + evolution papers (target stack)

HSM-II’s **self-improving company** story rests on three external anchors that map cleanly onto Company OS:

| Anchor | Role in HSM-II | Paper / repo |
|--------|----------------|--------------|
| **[@ax-llm/ax](https://github.com/ax-llm/ax)** | Typed programs, **AxGEPA** prompt/signature optimization, Gate-friendly structured outputs | [ax-llm/ax](https://github.com/ax-llm/ax) |
| **FlashEvolve** | Wall-clock throughput for evolution loops (async stages, staleness policies) | [arXiv:2605.08520](https://arxiv.org/pdf/2605.08520) |
| **Continual Harness** | Reset-free online refinement of harness state `(p, G, K, M)` from trajectories | [arXiv:2605.09998](https://arxiv.org/pdf/2605.09998) |

This doc is the **single map** for “we shall have” these three — what exists today, what is eval-only, and what is not started.

---

## 0. Ax / DSPy five components → compound AI engineering

[@ax-llm/ax](https://github.com/ax-llm/ax) structures AI engineering around five DSPy-aligned primitives. In compound systems literature these line up with **Evals, Interface, Inference, Call Graph, and Rendering** — task-independent layers you compose without collapsing them into one blob.

| Ax (DSPy) | Compound AI pillar | What it owns | HSM-II surface (today) |
|-----------|-------------------|--------------|------------------------|
| **Optimizers** | **Evals** | Search and improve programs from measured outcomes (GEPA, trainsets, Pareto fronts) | `POST /optimize-ax` (AxGEPA), `hsm_gepa`, `meta_harness.py`, eval-pack KPI verifiers, improvement-run promotion gates |
| **Signatures** | **Interface** | Stable typed I/O — the contract callers and the Gate depend on | Demo signature `task → answer, confidence, ship`; Rust `DspySignature` / `ResolvedSignature`; eval-pack schemas |
| **LMs** | **Inference** | Provider calls, models, keys, latency/cost | `AxAI` in `ax_runner.ts`, `model_gateway`, agent-chat model routing, spend ledger |
| **Modules** | **Call Graph** | Decompose work across models and code while keeping the **Interface** fixed | `ax()`, `flow()`, `AxAgent` (skills); Company OS `execute-worker`, Ralph reviewer loop, council/debate subgraphs |
| **Adapters** | **Rendering** | Task-independent strategies for **structured outputs**, reasoning traces, tool calls, images, PDFs | `CompletionEvent` NDJSON; Claude `stream-json` tool_use; `tool_catalog` + Executor MCP; multimodal paths via Hermes skills (not yet unified in Ax runner) |

**Rendering** sits below the Interface: the signature says *what* fields exist (`ship`, `confidence`, …); adapters decide *how* they are materialized (JSON schema, classifiers, tool-call envelopes, vision/PDF parsers) without changing the caller’s contract.

**Call graph** sits beside Inference: modules fan out to sub-agents, flows, or imperative code, but upstream still speaks the same signature. That is why HSM-II can swap **Execute** between `/run` (Claude Code + MCP), `/run-ax` (typed Ax turn), and native Hermes — the **Gate** stays on `CompletionEvent` + `ship`, not on which renderer produced the text.

```text
Evals (Optimizers)     ← meta-harness, GEPA, eval-pack — improve the program
Interface (Signatures) ← stable task → { answer, confidence, ship }
Inference (LMs)        ← providers + spend
Call Graph (Modules)   ← worker, Ralph, council, Ax flow/agent
Rendering (Adapters)   ← stream-json, NDJSON events, tools, structured Ax fields
```

**HSM-II operating loop mapping:**

| HSM phase | Dominant Ax pillar |
|-----------|-------------------|
| Signal / Frame | Signatures + policy (what task means; budget; DRI) |
| Execute | Call graph + inference + rendering |
| Gate | Interface (`ship`) + evals (verifiers, separate-reviewer) |
| Compound | Optimizers + adapters → memory, skills, harness deltas |

---

## 1. @ax-llm/ax + `services/claude-harness` (Tier-1 today)

**Package:** `services/claude-harness` depends on `@ax-llm/ax` (see `package.json`). Implementation: `src/ax_runner.ts`.

| Endpoint | What it does |
|----------|----------------|
| `POST /run-ax` | One typed turn: signature `task → answer, confidence, ship ∈ {approve, block}`; streams `CompletionEvent` NDJSON (same contract as `/run`). |
| `POST /optimize-ax` | **AxGEPA** over a labeled trainset; Pareto summary in `ax_optimize_complete`. |

**Why it matters for the Gate:** the Gate can verify `ship` and confidence without parsing free-form Claude Code prose. That is the DSPy-style “quality gate” primitive YC’s stack describes.

**Claude Code path (unchanged default):** `POST /run` still drives `claude -p --output-format stream-json`. Ax is **additive** — not a replacement.

**Skills:** `services/claude-harness/.claude/skills/ax-*` mirror upstream Ax capabilities (agent, GEPA, flow, memory, observability). Use them when extending signatures or optimization graphs.

**Env:** `HSM_AX_PROVIDER`, `HSM_AX_API_KEY` (or `ANTHROPIC_API_KEY` / `OPENAI_API_KEY`), `HSM_AX_MODEL`. See `services/claude-harness/README.md`.

**Rust / eval bridge:** `src/dspy.rs` and `hsm_gepa` produce offline bundles; live worker default remains Hermes/`hsm_console` unless explicitly routed to the harness Ax path.

---

## 2. FlashEvolve — async evolution orchestration (Tier-2 / roadmap)

**Paper:** [FlashEvolve: Accelerating Agent Evolution with Asynchronous Stage Orchestration](https://arxiv.org/pdf/2605.08520) (May 2026).

**Claim:** GEPA-style evolution is bottlenecked by **synchronized** Generate → Propose → Evaluate → Update stages and long-tail sample imbalance inside each stage. FlashEvolve overlaps stages with queues/workers and handles **language-space staleness** (discard, guard, or reflective patch).

**HSM-II touchpoints today (synchronous):**

| Stage (paper) | HSM-II surface | Status |
|---------------|----------------|--------|
| Generate | `hsm-eval`, meta-harness `evaluate_turn.py`, agent-chat NDJSON | ✅ traces |
| Propose | GEPA (`hsm_gepa`, `src/dspy.rs`), Ax `POST /optimize-ax` | ✅ offline / harness-local |
| Evaluate | eval-pack KPI verifiers, improvement-run promotion gates | ✅ |
| Update | `self_improvement/proposals/apply`, harness delta promotion scripts | ✅ piece-wise |

**Shipped (Evaluate slice):** `scripts/meta-harness/flash_evolve_eval.py` + `meta_harness.py --parallel-eval N` — bounded concurrent eval turns tagged with `pool_version` (= candidate_id). **Not yet:** multi-stage queues, reflective stale patching, speculative completion.

**Honest positioning:** FlashEvolve is the **performance layer** on top of algorithms we already run synchronously. Adopting it is bounded systems work on the meta-harness runner, not greenfield evolution theory.

**Suggested integration order:**

1. Profile one full `meta_harness.py` candidate (stage timings + tail latency).
2. Introduce queue-backed **Evaluate** workers first (largest batch imbalance).
3. Add artifact-pool version tags on proposal objects; default **Guarded Async** (`Δ_max` from env).
4. Optional **Reflective Async** for prompt/harness text artifacts only.

---

## 3. Continual Harness — online harness refinement (Tier-1 substrate, Tier-2 live loop)

**Paper:** [Continual Harness: Online Adaptation for Self-Improving Foundation Agents](https://arxiv.org/pdf/2605.09998) (May 2026).

**Claim:** Coding agents already have rich harness patterns; Company OS should implement the durable version natively. Embodied/long-horizon agents need **reset-free** refinement of prompt, sub-agents, skills, and memory from trajectory windows every **F** steps (after warm-up **W**) without depending on an external agent harness.

**HSM-II mapping** (`H = (p, G, K, M)`):

| Paper | Company OS |
|-------|------------|
| `p` | `agent-chat-prompt-policy`, worker system prompts, operator ethos |
| `G` | `company_agents`, personas, task spawn / DRI assignment |
| `K` | `capability_refs`, tool catalog, Agent Skills (`skills/`) |
| `M` | `company_memory_entries`, `llm-context`, L0/L1 summaries |
| Refiner every F steps | `company_os_refiner_pass.py`, `refiner-jsonl-pass.py` (eval-side) |
| `H ← H ⊕ Δ` | `company_os_delta_apply.py` + promotion gates (**review-first**) |

**Implemented (eval-side proving path):**

```text
meta_harness.py / evaluate_turn.py
  → results.json + NDJSON
  → company_os_refiner_pass.py
  → company_os_turns.jsonl
  → company_os_harness_delta_<n>.json  (review-only)
```

See **`docs/company-os/continual-harness-implementation-plan.md`** for milestones M1–M5 (LLM refiner, applier, task-local overlay, co-learning).

**Not implemented:** mid-episode live refiner inside `execute-worker` without reset; PRM → teacher relabel → soft SFT co-learning loop from the paper.

**Safety alignment with HSM-II Gate:** Continual Harness deltas must pass the same **three gates** as any harness change ([`HSMII_FIELD_COORDINATION.md`](../HSMII_FIELD_COORDINATION.md) §6): trace grounding, re-test, runtime mapping — plus **separate-verifier** on promotion paths (`company_os/separate_verifier.rs`).

---

## 4. How the three compose in the operating loop

```text
Signal  → triggers, subscriptions, failure events
Frame   → policies, DRI, spend budget, Ax signatures / GEPA contracts
Execute → claude-harness /run OR /run-ax OR native Hermes worker
Gate    → ship/block (Ax), separate-verifier, improvement-run gates, approvals
Compound→ memory, skills, harness deltas, GEPA bundles (promote after measure)
```

| Loop phase | Ax | FlashEvolve | Continual Harness |
|------------|----|-------------|-------------------|
| **Frame** | Typed signatures, GEPA trainsets | Faster search over same artifacts | Refiner targets `p,G,K,M` |
| **Execute** | `/run-ax` structured turn | Overlapped Generate/Evaluate workers | Trajectory `τ` for refiner |
| **Gate** | `ship: approve\|block` | Staleness policies before pool commit | Review-only Δ until promote |
| **Compound** | `/optimize-ax` Pareto front | Higher proposal throughput | `H ← H ⊕ Δ` after gates |

---

## 5. Tier honesty (marketing vs code)

| Claim | Tier |
|-------|------|
| Ax typed turns + AxGEPA in claude-harness | **Tier-1** — shipped in `ax_runner.ts` |
| Claude Code + Executor MCP `/run` | **Tier-1** |
| Continual Harness trace → delta artifacts | **Tier-1** eval substrate |
| Live reset-free refiner every F steps in production worker | **Tier-2** — planned (`continual-harness-implementation-plan.md`) |
| FlashEvolve async meta-harness / GEPA | **Tier-2** — not started |
| “Fully self-improving overnight” end-to-end pipeline | **Tier-2** — measure, do not lead marketing |

**One line:** [ax-llm/ax](https://github.com/ax-llm/ax) powers **typed execution and GEPA in the harness**; [Continual Harness](https://arxiv.org/pdf/2605.09998) defines **what to refine online**; [FlashEvolve](https://arxiv.org/pdf/2605.08520) defines **how to run that refinement fast** — HSM-II implements the substrate and synchronous slices; async/live closure is measured work on this map.

---

## Related docs

- [`services/claude-harness/README.md`](../../services/claude-harness/README.md) — `/run`, `/run-ax`, `/optimize-ax`
- [`execution-controller.md`](./execution-controller.md) — google/ax-style seq log, fork, controller registry
- [`docs/EVAL_AND_META_HARNESS.md`](../EVAL_AND_META_HARNESS.md) — eval artifacts, F-step stub, promoted config risk
- [`docs/company-os/continual-harness-implementation-plan.md`](./continual-harness-implementation-plan.md) — M1–M5 roadmap
- [`docs/HSMII_FIELD_COORDINATION.md`](../HSMII_FIELD_COORDINATION.md) — competency ratchet gates
