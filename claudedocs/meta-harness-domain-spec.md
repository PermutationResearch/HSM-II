# Domain Spec: HSM-II Company OS Agent-Chat Harness

## Domain Summary

**Task**: Each evaluation unit is one *operator turn* — a single user message sent to a Company OS agent through the `/api/company/tasks/{taskId}/execute-worker` endpoint. The Rust `AgentLoop` runs a ReAct cycle: it calls Claude, processes tool calls, and terminates when `finalize_response` fires.

**Fixed components**:
- Base model: `claude-opus-4-6` (or `claude-sonnet-4-6`) via Anthropic SDK
- Rust `AgentLoop` in `src/agent_core/loop_core.rs` — not changed during search
- Company OS Postgres schema and REST API surface

**Allowed to change (the harness)**:
- System prompt templates and framing (what persona context, company context, task context appears)
- Tool suite registered via `register_all_tools()` — which tools are exposed per-turn
- Memory retrieval: `VectorMemoryQueryTool` parameters (k, threshold, index path)
- Context window construction: how much task history, stigmergic notes, previous turns are injected
- Streaming NDJSON format passed to the TS layer (phase annotations, event ordering)
- `finalize_response` trigger logic (max-loop guard, confidence threshold)

**Optimization budget**: ~50 search turns (real Company OS tasks), ~15 held-out turns, ≈2–5 minutes per candidate evaluation, target ≤30 candidates per iteration.

---

## Harness and Search Plan

### Candidate harness shape

```rust
// Every candidate harness implements this trait:
trait AgentHarnessConfig {
    fn system_prompt(&self, persona: &Persona, task: &Task, company: &Company) -> String;
    fn tools(&self) -> Vec<Arc<dyn Tool>>;
    fn max_iterations(&self) -> usize;
    fn context_window_builder(&self) -> Box<dyn ContextBuilder>;
    fn memory_retrieval_config(&self) -> MemoryRetrievalConfig;
}
```

Or equivalently in the TS/Next.js layer as a JSON config blob passed to the worker:

```typescript
interface HarnessConfig {
  system_prompt_template: string;   // Handlebar-style slots: {{persona}}, {{task}}, {{company}}
  tool_allowlist: string[];          // subset of registered tools
  max_loop_iterations: number;       // default 12
  memory_k: number;                  // VectorMemoryQueryTool top-k
  context_history_turns: number;     // how many prior turns to include
  inject_stigmergic_notes: boolean;  // include stigmergic notes in context
}
```

### Baselines

| Baseline | Description |
|----------|-------------|
| `baseline_v1` | Current production config: no memory injection, default system prompt, all tools active |
| `baseline_v2_memory` | Adds VectorMemoryQueryTool with k=5 before every turn |
| `baseline_minimal_tools` | Only `bash`, `read`, `write`, `finalize_response` |
| `baseline_rich_context` | Injects full task history + stigmergic notes + 3 prior turns |

### First search loop

Start with system prompt variations + context window size. These two levers have the highest expected signal-to-noise with lowest evaluation cost. Memory retrieval and tool subsetting come in iteration 2.

---

## Evaluation Plan

### Search set

50 operator turns sampled from real Company OS tasks:
- 15 engineering tasks (bash/code focus)
- 15 research tasks (web search, document synthesis)
- 10 planning tasks (multi-step with spawned sub-agents)
- 10 stigmergic/coordination tasks (reading notes, updating state)

### Held-out test set

15 turns not used during search — sampled from a different time window to prevent template leakage.

### Primary metrics

| Metric | Measurement |
|--------|-------------|
| **Task completion** | `finalize_response` fires AND response passes human spot-check rubric (1–3 scale) |
| **Loop efficiency** | Number of tool calls before `finalize_response` (lower = better for cost) |
| **Token cost** | Total input + output tokens per turn |
| **Latency p50** | Wall-clock seconds from task start to `done` NDJSON line |

### Secondary metrics

- `final_answer` text quality score (rubric-based, 5-point scale)
- Rate of `max_iterations` exhaustion without `finalize_response` (failure mode)
- Rate of empty/stub `finalize_response` calls (rejection guard triggered)

### Noise and leakage

- Each turn evaluated 2× with different random seeds; average scores
- Search set and held-out set are time-disjoint (no shared task templates)
- Persona names anonymized in evaluation rubric to prevent evaluator bias

### Runtime per candidate

~2–5 min for 50-turn search set at 10 concurrent workers. Acceptable for 30 candidates/iteration.

---

## Experience and Logging

### Offline traces

- Company OS Postgres `agent_runs` table: all prior turn executions with tool calls, latency, token counts
- NDJSON stream logs captured in `~/.hsm/logs/turns/` (structured per-turn)
- Stigmergic notes in `hsm_task_notes` table — high-signal for context injection experiments

### What to store per candidate run

Default on disk: `~/.hsm/meta-harness/` when home is writable; otherwise `<repo>/.meta-harness/` (see `scripts/meta-harness/meta_harness.py` and `HSM_META_HARNESS_DATA_DIR`).

```
<meta-harness-root>/
  candidates/
    {iteration}_{candidate_id}/
      harness_config.json          # the exact config that was evaluated
      results/
        {turn_id}.ndjson           # full streaming output
        {turn_id}.score.json       # evaluation scores
      summary.json                 # aggregate metrics across all turns
  frontier.json                    # Pareto frontier: (completion_rate, token_cost)
  evolution_log.jsonl              # one record per candidate
```

### CLI for run history

```bash
hsm-mh list                        # show all candidates + scores
hsm-mh inspect {candidate_id}      # show config + per-turn breakdown
hsm-mh compare {id1} {id2}         # side-by-side metric diff
hsm-mh frontier                    # print Pareto-optimal candidates
```

---

## Implementation Notes for HSM-II

### Why Meta-Harness is a strong fit

- **Repeated tasks**: Every Company OS turn is structurally similar — persona + task context → tool calls → finalize
- **Fixed base model**: Claude is frozen; the harness (context assembly, tool suite, prompt) is the search space
- **Measurable loop**: `finalize_response` is a binary signal; token cost and latency are exact
- **Large harness search space**: system prompt × tool allowlist × context size × memory k = thousands of combinations
- **Offline traces exist**: `agent_runs` Postgres table + NDJSON logs

### Proposer agent

The proposer is Claude Code (this session). It reads:
- `harness_config.json` of the best current candidate
- `evolution_log.jsonl` (prior attempts + scores)
- Representative turn transcripts from failures

It proposes a new `harness_config.json` diff as a structured edit.

### Integration point

The harness config is injected at the `POST /api/company/tasks/{taskId}/execute-worker` call site in `agent-chat-stream-server.ts`. A thin shim reads `active_config.json` under the same meta-harness data root as the Python harness (default `~/.hsm/meta-harness/`, or repo-local / `HSM_META_HARNESS_DATA_DIR`) and merges it into the request body. No Rust changes needed per iteration.

---

## Open Questions and Unknowns

| Question | Status | Proposed default |
|----------|--------|-----------------|
| Rubric for human spot-check | unknown | Use 3-point scale: 0=wrong/incomplete, 1=acceptable, 2=excellent |
| Max candidates per iteration | unknown | 30 |
| Parallelism for turn evaluation | unknown | 10 concurrent workers |
| Whether to include `SpawnSubAgentTool` in search space | unknown | Yes — sub-agent spawning is a key harness decision |
| Memory vector index warm-start | unknown | Use existing `~/.hsm/vector/` index if present |
| Proposer model | Claude Sonnet 4.6 | Claude Sonnet 4.6 (cost-effective for proposer) |
| Whether to search over streaming format | No | Out of scope for v1 |
