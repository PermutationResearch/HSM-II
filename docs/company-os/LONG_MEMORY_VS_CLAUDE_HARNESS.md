# Long memory: Claude harness vs LongMemEval vs Company OS

## What `services/claude-harness` actually does

The Node **Claude harness** (`runner.ts`) is **not** a semantic long-memory system like LongMemEval’s haystack.

It:

- Runs **Claude Code** (`claude -p --output-format stream-json`) and optionally wires **MCP executor** tools.
- Persists a **session file** under `HSM_CLAUDE_HARNESS_SESSION_DIR` (default `~/.hsmii/company-os/claude-harness/sessions/<task>.json`): rolling `raw_lines`, `events`, `pending` (elicitation/approval), resume tokens.
- Translates Claude stream lines into **`CompletionEvent`** shapes that match **`src/runtime_control.rs`** so the Company Console and Rust gates see consistent tool telemetry.

That persistence is **harness continuity** (replay, resume, debugging), not **ranked retrieval over months of facts**.

### What claude-harness does *not* implement (vs Company OS workers)

| Concern | Claude harness | Company OS `execute-worker` / agent-chat dispatch |
|--------|----------------|-----------------------------------------------------|
| **Company org memory** | No — Claude reads **files in cwd** + MCP `execute` | **`company_memory_search` / `company_memory_append`**, hybrid **`HSM_MEMORY_*`** on the server, stigmergic notes, **`llm-context`** |
| **Delegation to another “employee”** | No first-class task graph — you’d encode it in the Claude session or MCP | **`company_create_task`** (`checked_out_by`, `parent_task_id`), **`company_list_tasks`**, optional **`POST …/spawn-subagents`** (rules) |
| **Policy / playbook** | Claude system + your MCP tools | Injected **worker prompt** in `company_os/mod.rs` — including **`company_worker_retrieval_delegation_playbook_markdown`** (retrieval + delegation + collaboration). Disable with **`HSM_COMPANY_WORKER_RETRIEVAL_PLAYBOOK=0`**. |

## What gives “good LongMemEval” scores

LongMemEval is driven by **`hsm-longmemeval`** → **`HsmRunner`** in **`src/eval/runner.rs`**:

- **Stored beliefs** + optional **embedding index**.
- **`build_ranked_context`**: score beliefs and session summaries against the question, domain, task, temporal expansion (`expand_temporal_query`), char budgets, diversity caps (`max_beliefs_per_session`).
- **`history_as_messages`** in **`hsm_longmemeval.rs`**: each haystack session prefixed with explicit **session date** metadata so the model can anchor time.

Good scores come from **inject_memory_context**, retrieval thresholds, and (when enabled) **embeddings** — see **`HsmRunnerConfig`** and **`DomainMemoryProfile`** in `runner.rs`.

## Where “good memory” lives in production (Company OS)

Operator/worker chat does **not** automatically use `HsmRunner`; it uses **Company OS routes** and bounded context:

- **Companion transcript**: `chat_thread_messages` is the append-only source of AgentChat dialogue. `chat_thread_summary_nodes` stores source-linked pairwise summaries for older turns; recent turns remain verbatim and query matches can recall exact older messages.
- **Task handoffs**: `tasks.context_notes` and **`/api/company/tasks/.../llm-context`** carry operational task notes and the task addon. They are not the companion chat backscroll.
- **Company memory API**: **`/api/company/companies/{id}/memory`** (hybrid FTS + vector + recency when configured — see **`HSM_MEMORY_*`** env in `.env.example`).
- **Worker prompts** are built in Rust: **`build_worker_context_prefix`**, skill blocks, checkouts — see `post_execute_task_worker` in **`src/company_os/mod.rs`**.

To move **closer to LongMemEval quality** in the product:

1. **Write company-wide durable facts** into company memory and task-specific operational decisions into handoff notes; conversational continuity lives in the companion transcript.
2. **Turn on and tune** hybrid retrieval (`HSM_MEMORY_*`, embedder if used).
3. **Date-stamp** important operational notes so temporal questions have anchors (same idea as LongMemEval’s per-session date line).
4. **Run `hsm-longmemeval --mode hsm`** as a regression track; tune **`HsmRunnerConfig`** / domain profiles in eval config, then align **injection budgets** with what the worker actually receives from `llm-context`.

## Summary

| Layer | Role for “memory” |
|--------|-------------------|
| **claude-harness (TS)** | Session + event log for harness runs; **telemetry parity** with Rust |
| **HsmRunner + LongMemEval** | **Benchmark** for ranked belief/summary injection and temporal handling |
| **Company OS memory + companion transcript + handoffs** | **Production** long-horizon recall through durable dialogue, operational context, and retrieved company facts |

The harness “memory” file is the wrong lever for LongMemEval-style recall; use **eval `HsmRunner` settings** for methodology and **company memory + task context** for runtime.
