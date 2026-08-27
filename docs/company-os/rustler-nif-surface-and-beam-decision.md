# Rustler NIF surface + BEAM decision (Company OS)

Maps the optional **`company_os_native`** Rustler crate onto the **current HSM-II native spine** (`hsm_console`, Postgres ledger, Next console). Use this when evaluating whether to adopt **Elixir/BEAM + Rustler** or stay **Rust-monolith-first**.

**Status (2026-06):** BEAM/Rustler is a **deliberate non-goal** until explicitly selected. The canonical product path remains `docs/company-os/CANONICAL_PRODUCT_PATH.md`.

**§6.1 implemented (2026-06-03):** Library extraction landed — handlers delegate to `src/company_os/native_api.rs`; `native/company_os_native` re-exports the contract.

**§6.2 bridge implemented (2026-06-04):** `native/company_os_native --features nif` now builds a real optional Rustler bridge for the safe parts of the contract: `grade_artifact/2`, `dynamic_workflow_plan/2`, `open_region/1`, `region_info/1`, `cancel_region/1`, `snapshot_envelope/1`, `runtime_status/0`, and `gepa_status/0`. `run_skill/2` validates input and returns a typed unavailable envelope until a BEAM-owned `ConsoleState` resource and Tokio runtime are deliberately wired.

---

## 1. Decision: stay Rust-native vs adopt BEAM + Rustler

### Problem statement

Company OS needs a **fault-tolerant orchestrator** (workflows, supervision, operator UI, A/B routing) and a **high-performance execution engine** (ReAct loops, tool calls, snapshots, grading, optional Python optimizers). The question is whether those roles should live in **one Rust binary** or split across **BEAM (orchestrator) + Rustler NIF (engine)**.

### Option A — Stay Rust-native (current)

| Pros | Cons |
|------|------|
| Single deploy artifact: `hsm_console` | No Erlang distribution / hot code reload for orchestration |
| Zero boundary tax — ReAct, tools, Axum routes share `ConsoleState` + `PgPool` | Process isolation is at **run/task** granularity, not BEAM-process-per-agent |
| Ops matches existing stack (Postgres, Next, sidecar harness) | LiveView approval UI would require Phoenix adoption or HTTP to Next |
| Python stays out-of-process by default (`HSM_GEPA_SERVICE_URL`) — simpler than PyO3+BEAM | Horizontal scale = identical Rust replicas, not BEAM clustering |
| Already proven: sacred loops, meta-harness, SDK, snapshots | Adding BEAM later is a **rewrite of the control plane**, not a thin NIF drop-in |

**Choose A when:** the team is Rust-first, orchestration is ledger + HTTP + Next, and you do not need multi-node Erlang semantics.

### Option B — BEAM orchestrator + Rustler NIF engine

| Pros | Cons |
|------|------|
| Supervision trees restart individual agent/workflow processes | Two runtimes + NIF ABI coupling on every release |
| LiveView for operator approval, GenServers for workflow state | Long ReAct loops need **dirty NIFs** or Rust thread pool + message passing |
| Erlang distribution for multi-node routing | NIF panic still kills the VM (safer than C, not safer than OS process) |
| Rustler gives memory-safe, zero-copy boundary vs raw C NIFs | PyO3 inside NIF adds GIL + scheduler rules — often worse than HTTP GEPA service |
| Clean split: Elixir owns policy; Rust owns compute | Must re-home Postgres access (Elixir Ecto vs Rust sqlx) or pick one owner |

**Choose B when:** the product is **Phoenix/LiveView-first**, you need BEAM clustering, and Rust is strictly the compute kernel.

### Option C — Separate Rust worker binary (no Rustler)

| Pros | Cons |
|------|------|
| Strongest crash isolation | Highest latency — JSON/HTTP or gRPC per hot call |
| BEAM or Elixir-less k8s can scale workers independently | Harder zero-copy; snapshot bytes serialize at boundary |
| Same Rust codebase, different `main` | Two deploy units, version skew risk |

**Choose C when:** untrusted tool sandboxes or GPU-heavy workers must not share the orchestrator address space.

### Recommendation (today)

**Stay on Option A** until a measured requirement fails on Rust-native grounds:

- Need BEAM distribution or LiveView as the primary operator surface
- Need per-agent OS processes with sub-second restart without restarting `hsm_console`
- Profiling shows HTTP sidecars are too slow *and* in-process PyO3 beats GEPA HTTP on held-out evals

If B is selected later, use the NIF surface in §2–§4 — do **not** duplicate business logic in Elixir; keep Postgres writes in Rust or pick one DB layer.

### Updated decision matrix (2026 lens)

| Trigger | Stay Rust-native (A) | Flip to BEAM + Rustler (B) |
|---------|----------------------|----------------------------|
| Orchestration needs | Ledger + HTTP + Next | Dynamic workflows, per-agent supervision, LiveView approval |
| Scale | < ~10k concurrent ReAct runs | 100k+ agents, multi-node routing |
| Isolation | Task/run granularity is enough | BEAM process-per-agent + automatic restart |
| Operator UI | Next.js sufficient | LiveView + real-time approval becomes primary |
| asupersync usage | Works inside Tokio (default) | Supervised NIF `ResourceArc<Region>` when eval gate passes |

Until one of the **Flip** column triggers fires → keep Option A; the NIF surface is a **ready contract**, not a runtime requirement.

---

## 2. Proposed crate layout

```text
native/company_os_native/          # Rustler NIF crate (optional)
  Cargo.toml                       # rustler = "0.34", shared types from hyper-stigmergy lib
  src/lib.rs                       # native API re-export + feature-gated NIF module
  src/nif.rs                       # #[rustler::nif] exports + ResourceArc region wrapper

apps/company_os/                   # Elixir app (future)
  lib/company_os/
    worker_supervisor.ex           # one AgentRun per GenServer
    workflow_pipeline.ex           # dynamic workflow executor
    promotion_gate.ex              # human/LiveView approval
  mix.exs                          # {:company_os_native, path: "../../native/company_os_native"}
```

**Rule:** NIF functions are **thin adapters** over existing `src/company_os/*` and `src/tools/*` — same as today's Axum handlers, minus HTTP serialization.

---

## 3. NIF API ↔ current HSM-II mapping

Elixir module: **`CompanyOsNative`**. All IDs are UUID strings. JSON payloads use `Jason` on the Elixir side and `serde_json::Value` / typed structs on the Rust side.

### 3.1 Lifecycle & runtime status

| Elixir NIF | Args → Return | Current implementation |
|------------|---------------|------------------------|
| `init/1` | `config_map` → `:ok` | `ConsoleState` init in `src/bin/hsm_console.rs` — opens `PgPool`, tool registry, env flags |
| `runtime_status/0` | `()` → map | `GET /api/company/runtime/...` + `runtime_console::router()` — Tokio, asupersync, PyO3, GEPA, browser shim lanes |
| `structured_runtime_status/0` | `()` → map | `src/company_os/structured_runtime.rs` — `HSM_ASUPERSYNC_RUNTIME` gate |
| `python_ffi_status/0` | `()` → map | `src/company_os/python_ffi.rs` — `python-ffi` feature gate |

```elixir
# Elixir usage (future)
{:ok, _} = CompanyOsNative.init(%{"database_url" => System.get_env("HSM_COMPANY_OS_DATABASE_URL")})
CompanyOsNative.runtime_status()
```

### 3.2 Worker execution (core hot path)

| Elixir NIF | Args → Return | Current implementation |
|------------|---------------|------------------------|
| **`run_skill/2`** | `task_id`, opts map → result map | `POST /api/company/tasks/:task_id/execute-worker` → `http_worker::post_execute_task_worker` |
| `resolve_backend/2` | `prompt`, opts → `"rlm_repl" \| "hsm_native_worker"` | `rlm_repl::resolve_execute_worker_backend` |
| `build_context_prefix/3` | `company_id`, `task_id`, `actor` → binary | `http_worker::build_worker_context_prefix` |
| `append_run_telemetry/3` | `task_id`, telemetry map → `:ok` | `POST .../run-telemetry` |

**Opts map keys** (mirror `ExecuteTaskWorkerBody`):

| Key | Type | Rust field |
|-----|------|------------|
| `actor` | string | `ExecuteTaskWorkerBody.actor` |
| `prompt` | string | `ExecuteTaskWorkerBody.prompt` |
| `skill_slug` | string | default `"operator-chat"` |
| `ralph_iterations` | 0..5 | Ralph loop cycles |
| `risk_level` | `"high"` \| nil | Extended preflight |
| `backend` | `"rlm_repl"` \| `"hsm_native_worker"` | ReAct vs executor REPL; `native_hermes` is a legacy input alias |
| `worker_lane` | `"worker_lite"` \| `"worker_full"` | Tool/budget envelope |

**Return map** (mirror HTTP JSON):

```elixir
%{
  "run_id" => uuid,
  "status" => "completed" | "error" | "running",
  "backend" => "hsm_native_worker" | "rlm_repl",
  "tool_calls" => integer,
  "log_tail" => string,
  "agent_reply" => string | nil
}
```

**Rust internals (unchanged):**

- `hsm_native_worker` → `enhanced_agent` native ReAct loop (`src/personal/enhanced_agent.rs`)
- `rlm_repl` → `rlm_repl::run_execute_worker_rlm` (TypeScript executor + host tools)
- Trace routing → `trace_router::route_worker_path` when `HSM_TRACE_ROUTER` enabled

```rust
// NIF adapter shape (future) — calls existing code
#[rustler::nif(schedule = "DirtyCpu")]
fn run_skill(task_id: String, opts: Term) -> NifResult<Term> { /* decode → post_execute_task_worker inner */ }
```

Use **`schedule = "DirtyCpu"`** (or dedicated thread pool) for full ReAct runs — never block a normal scheduler.

### 3.3 Tool execution (MCP-compatible registry)

| Elixir NIF | Args → Return | Current implementation |
|------------|---------------|------------------------|
| `list_tools/1` | filter map → list | `tool_catalog` + `ToolRegistry` (`src/tools/registry.rs`) |
| `call_tool/3` | `name`, params map, scope map → result map | Same path as worker `tool_use` — `company_tool_call` or direct registry |
| `call_tools_batch/1` | `%{"calls" => [...]}` → map | `execute_tools_batch` (`src/tools/batch_tools.rs`) |

**Priority `company_*` tools** (already registered — NIF exposes by name):

| Tool name | Role |
|-----------|------|
| `company_retrieval_program_run` | Bounded retrieval program |
| `company_snapshot_session_run` | Capture/freeze session state |
| `company_workspace_session_run` | Ephemeral workspace sessions |
| `company_dynamic_workflow_run` | Workflow plan artifact (`plan` / `record`) |
| `company_browser_snapshot_capture` | Headless browser via `HSM_BROWSER_SHIM_URL` |
| `company_memory_search` / `company_memory_append` | Memory arbitrator writes |
| `company_create_task` / `company_update_task` | Ledger mutations |
| `company_tool_discover` / `company_tool_describe` / `company_tool_call` | Tool catalog indirection |

Scope map should carry `company_id`, `task_id`, `run_id`, `actor` — same as `company_os_tools` injects today (replaces env vars inside tokio tasks).

### 3.4 Snapshots

| Elixir NIF | Args → Return | Current implementation |
|------------|---------------|------------------------|
| `snapshot_create/2` | `company_id`, body map → map | `POST .../snapshots` — `snapshot_service::create_snapshot` |
| `snapshot_get/2` | `company_id`, `snapshot_id` → map | `GET .../snapshots/:id` |
| `snapshot_list/2` | `company_id`, query map → list | `GET .../snapshots` |
| `snapshot_replay/2` | `company_id`, `snapshot_id` → envelope | `GET .../snapshots/:id/replay` |

Body keys mirror `CreateSnapshotBody`: `workflow`, `source_system`, `state`, `dom_summary`, `screenshot_ref`, `golden_labels`, `metadata`, optional `task_id` / `run_id`.

Hash/version logic stays in `snapshot_service::snapshot_hash` — deterministic for eval/promotion.

### 3.5 Grading & eval (artifact quality)

There is no single `grade_artifact/1` Rust function today. Grading is **distributed**:

| Elixir NIF (proposed) | Args → Return | Current implementation |
|-----------------------|---------------|------------------------|
| **`grade_artifact/2`** | artifact map, rubric opts → grade map | **New thin wrapper** composing: |
| | | • `scripts/meta-harness/evaluate_turn.py` — turn KPIs |
| | | • `scripts/meta-harness/kpi_verifier.py` — DB-grounded task checks |
| | | • `eval_packs` scorer catalog — `GET /api/company/eval-pack/scorer-catalog` |
| | | • Run event payload `event_type: "artifact_grade"` via `run_execution_events` |
| `eval_pack_get/1` | `company_id` → YAML/binary | `GET .../eval-pack` |
| `eval_kill_criteria_evaluate/2` | `company_id`, context → map | `POST .../kill-criteria/evaluate` |

Proposed return shape:

```elixir
%{
  "passed" => boolean,
  "score" => float,
  "rubric" => string,
  "signals" => %{"execution_verified" => true, "tool_calls" => 3, ...},
  "failure_class" => nil | string
}
```

On BEAM, **`grade_artifact` should be a dirty NIF or Port** — meta-harness scoring can run 100ms–30s.

### 3.6 GEPA / Python optimizer

| Elixir NIF | Args → Return | Current implementation |
|------------|---------------|------------------------|
| `gepa_optimize/2` | `company_id`, body map → map | `POST .../gepa/optimize` — `gepa_service::optimize_gepa` → `HSM_GEPA_SERVICE_URL` |
| `python_call/3` | module, function, args | `python_ffi` feature only — **discouraged default** |

Default path: NIF → HTTP to Python GEPA service (same as today). PyO3 embed only when profiling proves copy overhead dominates.

### 3.7 Promotion & A/B registry

| Elixir NIF | Args → Return | Current implementation |
|------------|---------------|------------------------|
| `promotion_experiment_create/2` | `company_id`, body → map | `POST .../promotion-experiments` |
| `promotion_experiment_promote/3` | `company_id`, `experiment_id`, opts → map | `POST .../promotion-experiments/:id/promote` |
| `promotion_experiment_rollback/3` | same | `POST .../promotion-experiments/:id/rollback` |
| `runtime_policy_activate/2` | `company_id`, delta_id | `runtime_policy_activation` routes |
| `trace_skill_propose/2` | trace context | `trace_skill_promotion` routes |

Elixir owns **approval UI + GenServer timers**; Rust NIF owns **ledger writes** (same as Axum handlers today).

### 3.8 Run events (typed trace)

| Elixir NIF | Args → Return | Current implementation |
|------------|---------------|------------------------|
| `run_events_list/2` | `run_id`, query → list | `GET .../agent-runs/:run_id/execution-events` |
| `run_event_append/2` | `run_id`, event map → map | `POST .../execution-events` — schema `hsm.company_os.action_event.v1` |

Elixir supervisors subscribe via `after_seq` polling or Postgres `LISTEN` — same contract as SDK `listRunEvents/appendRunEvent`.

### 3.9 Dynamic workflows (asupersync-ready)

| Elixir NIF | Args → Return | Current implementation |
|------------|---------------|------------------------|
| `dynamic_workflow_plan/2` | params → artifact | `company_dynamic_workflow_run` action `plan` |
| `dynamic_workflow_record/2` | artifact → persisted | action `record` — schema `company_os_dynamic_workflow.v1.json` |

**Future asupersync executor** (not linked today):

| Resource | Elixir type | Rust type |
|----------|-------------|-----------|
| `open_region/1` | `%Region{}` | `ResourceArc<AsupersyncRegion>` wrapping `asupersync::Cx` |
| `spawn_step/3` | region, step spec → ref | Region-owned task; capability-gated tool effects |
| `cancel_region/1` | region → `:ok` | Deterministic cancellation + replay tests |

Current status: in an `asupersync-runtime` feature build, `HSM_ASUPERSYNC_RUNTIME=1` activates the **experimental coding-worker cancellation/drain adapter**. Parent cancellation propagates through a real asupersync `Cx`; the region finalizes only after the external process group is terminated and its direct child reaped. Company OS persists bounded admission/cancellation/cleanup replay events atomically with region identity and verifies their append-only sequence and digest on restart. This is durable replay evidence, not executable cancellation replay or promotion evidence. Builds without the feature refuse the request explicitly. Tokio remains the default until held-out evidence and independent promotion review pass.

---

## 4. Resource types (Rustler `ResourceArc`)

These replace opaque handles that today live inside `ConsoleState` or process-local scope:

```rust
// native/company_os_native/src/resources.rs (future)

pub struct NativeRuntime;      // PgPool + ToolRegistry + env — one per BEAM node
pub struct AgentRunHandle;     // run_id + task_id + company_id + backend label
pub struct SnapshotReader;     // mmap-friendly replay envelope
pub struct WorkspaceSession;   // ephemeral session root — mirrors workspace_session_run
pub struct BrowserSession;     // browser shim connection
pub struct AsupersyncRegion;   // optional — region-owned workflow steps
```

Elixir pattern:

```elixir
{:ok, run} = CompanyOsNative.Run.open(task_id, opts)
CompanyOsNative.Run.call_tool(run, "company_memory_search", %{"query" => "DRI"})
CompanyOsNative.Run.close(run)
```

Prefer **short-lived runs** inside supervised GenServers; do not leak `ResourceArc` across node restarts.

---

## 5. Architecture diagram

### Current (Rust-native)

```mermaid
flowchart TB
  Next["Next.js company-console"]
  Console["hsm_console\nAxum + Tokio + ReAct + tools"]
  PG["Postgres Company OS"]
  GEPA["GEPA HTTP service"]
  Harness["meta-harness Python"]
  Next --> Console
  Console --> PG
  Console -.-> GEPA
  Harness -.-> Console
```

### Proposed (BEAM + Rustler)

```mermaid
flowchart TB
  LV["Phoenix LiveView\napproval + dashboards"]
  Beam["Elixir supervisors\nworkflows · A/B · promotion gates"]
  NIF["company_os_native\nRustler NIF"]
  Core["hyper-stigmergy lib\n(same code as today)"]
  PG["Postgres"]
  GEPA["GEPA HTTP or PyO3"]
  LV --> Beam
  Beam --> NIF
  NIF --> Core
  Core --> PG
  NIF -.-> GEPA
```

**Shared kernel:** `src/company_os/*`, `src/tools/*`, `rlm_repl.rs`, `snapshot_service.rs` — compiled into both `hsm_console` (today) and `company_os_native` (future).

---

## 6. Migration path (if Option B is chosen)

### 6.1 Library extraction (done — Option A + B shared)

| Inner function | Module | HTTP handler |
|----------------|--------|--------------|
| `execute_worker_inner` / `run_skill` | `native_api.rs` ← `http_worker.rs` | `POST …/execute-worker` |
| `snapshot_*_inner` | `native_api.rs` ← `snapshot_service.rs` | `/snapshots` routes |
| `grade_artifact_inner` | `native_api.rs` | run-event / promotion gates |
| `dynamic_workflow_plan_inner` | `dynamic_workflow.rs` | `company_dynamic_workflow_run` tool |
| `open_region` | `asupersync_region.rs` | future asupersync executor |

Crate: `native/company_os_native` — re-exports `hyper_stigmergy::company_os::native_api`.

```bash
# Default (no Elixir)
bash scripts/cargo-reliable.sh check -p company_os_native

# Rustler bridge (optional BEAM)
bash scripts/cargo-reliable.sh check -p company_os_native --features nif
```

### 6.2 Remaining steps (when flipping to B)

1. ~~Extract library boundary~~ — **done** (§6.1).

2. **Add Rustler crate** — **done for the thin bridge.** `company_os_native --features nif` builds real value NIFs and `ResourceArc<Region>` handles. Heavy `run_skill` still needs a `ConsoleState` resource + Tokio runtime before BEAM cutover.

3. **Elixir control plane only** — GenServer per agent run, DynamicSupervisor for workflows, Postgres NOTIFY for run events. **Do not reimplement** tool catalog or memory arbitrator in Elixir.

4. **Dual-run period** — `hsm_console` stays for Next console; BEAM handles new workflow scheduler lanes. Same Postgres schema.

5. **Cutover gate** — sacred loops pass on BEAM path; meta-harness KPIs within noise of Rust-native baseline; operator approval flows work in LiveView.

6. **Deprecate** — only after cutover: slim `hsm_console` to HTTP-compat shim or retire routes duplicated in Phoenix.

---

## 7. What not to put in the NIF

| Concern | Owner |
|---------|--------|
| Operator chat UX, NDJSON streams | Next.js (today) or LiveView (BEAM path) |
| Sacred loop test orchestration | `bash scripts/company-os-sacred-loops.sh` |
| Eval promotion file artifacts | `scripts/meta-harness/company_os_promote_runtime_policy.py` |
| OpenAPI / SDK contract | Unchanged — external clients still hit HTTP |
| Governance human gates | Elixir/LiveView or Next — not inside dirty NIF |

---

## 8. Quick reference — HTTP route index for NIF authors

| Domain | Route prefix | Rust module |
|--------|--------------|-------------|
| Worker | `POST /api/company/tasks/:id/execute-worker` | `http_worker.rs` |
| Snapshots | `/api/company/companies/:id/snapshots` | `snapshot_service.rs` |
| GEPA | `POST .../gepa/optimize` | `gepa_service.rs` |
| Promotion A/B | `.../promotion-experiments` | `promotion_registry.rs` |
| Run events | `.../agent-runs/:run_id/execution-events` | `run_execution_events.rs` |
| Runtime status | `/api/company/runtime/...` | `runtime_console.rs` |
| Eval packs | `.../eval-pack` | `eval_packs.rs` |
| Memory | `/api/company/companies/:id/memory/...` | `company_memory.rs`, `memory_arbitrator.rs` |

---

## 9. Summary

| Layer | Today | With Rustler (future) |
|-------|-------|------------------------|
| Orchestrator | `hsm_console` + Next + Postgres events | Elixir/BEAM supervisors + LiveView |
| Execution engine | In-process Rust (Tokio) | Same Rust, via `company_os_native` NIF |
| Python/GEPA | HTTP service (default) | HTTP (default) or PyO3 feature |
| asupersync | Status flag only | `ResourceArc<Region>` when eval gate passes |
| `run_skill` | HTTP `execute-worker` | Dirty NIF placeholder until `ConsoleState` resource is wired |
| `grade_artifact` | meta-harness + eval_packs (distributed) | Dirty NIF wrapper composing existing scorers |

**Bottom line:** Rustler is the right glue **if** you adopt BEAM. **§6.1 + the thin §6.2 bridge are landed:** handlers and `company_os_native` share one `native_api` module, while the NIF feature exposes safe value functions and resource handles without changing the default Rust-native runtime.

---

## 10. Quick wins (no BEAM required — landed 2026-06-03)

| Win | Location |
|-----|----------|
| Public API contract: `run_skill`, `grade_artifact`, `snapshot_*`, `dynamic_workflow_plan_inner` | `src/company_os/native_api.rs` |
| NIF schedule comments on hot paths | `http_worker.rs`, `native_api.rs`, `dynamic_workflow.rs`, `asupersync_region.rs` |
| `AsupersyncRegion` library handle | `src/company_os/asupersync_region.rs` |
| Rustler bridge (`grade_artifact`, `dynamic_workflow_plan`, `snapshot_envelope`, `runtime_status`, `gepa_status`, `open_region` resource, `region_info`, `cancel_region`; `run_skill` typed-unavailable until `ConsoleState` resource) | `native/company_os_native/src/nif.rs` |
| GEPA stays HTTP | unchanged — `gepa_service.rs` |
