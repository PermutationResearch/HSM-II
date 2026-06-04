# HSM-II repo map

This file is the short operating map for humans and agents. Its job is to
separate the product spine from research lanes, generated artifacts, and legacy
surfaces so future work starts from the same picture.

## Product spine

These are the primary Company OS runtime surfaces.

| Path | Role |
|------|------|
| `src/bin/hsm_console.rs` | Company OS HTTP API for the Next.js console. Loads `.env`, connects Postgres, runs migrations, starts background workers. |
| `src/company_os/` | Postgres-backed Company OS operational graph: companies, tasks, agents, memory, governance, eval packs, connectors, runtime daemons, workflows, and promotion paths. |
| `migrations/` | Durable schema for Company OS. Treat migrations as product contracts. |
| `web/company-console/` | Primary operator UI. Workspace dashboard, issues/tasks, agents, runtime, memory, quality/evals, credentials, models, workflows. |
| `src/bin/hsm_daemon.rs` | Local execution daemon that polls Company OS, checks out tasks, runs a configured agent CLI, and reports results. |
| `crates/hsm-api-contract/` | Shared API request/response types used to prevent handler/caller drift. |
| `scripts/company-os-up.sh` | Preferred local launch path for the Company OS stack. |

## Research and evaluation lanes

These are valuable, but they are not automatically live product behavior unless
a product integration explicitly consumes their approved outputs.

| Path | Role |
|------|------|
| `src/bin/hsm_eval.rs`, `src/bin/hsm_meta_harness.rs`, `src/bin/hsm_outer_loop.rs` | Eval and outer-loop binaries. Produce artifacts and candidate configs. |
| `src/bin/hsm_longmemeval.rs`, `src/bin/hsm_native_eval.rs`, `eval/`, `eval-packs/` | Benchmark/evaluation surfaces. |
| `scripts/meta-harness/` | Python meta-harness, scoring, refiner, and training-export tooling. |
| `src/dream/`, `src/trace2skill/`, `src/cass/`, `src/gepa/` | Learning and skill-synthesis components. Wire through Company OS promotion before treating as live behavior. |
| `experiments*`, `test_experiments/`, `meta_harness_runs/` | Experiment outputs and historical search spaces. |
| `external_integrations/auto-harness-*` | External benchmark integrations. |

## Legacy, demo, or alternate surfaces

These may still compile or be useful for demos, but they are not the primary
Company OS product path unless a task explicitly says otherwise.

| Path | Role |
|------|------|
| `src/main.rs` / default `hyper-stigmergy` binary | Large historical TUI/API surface with many subsystems. Not the primary Company OS launch path. |
| `src/bin/hypergraphd.rs` | Compatibility/proxy server with several stub/proxy routes. |
| `src/bin/personal_agent.rs` | Personal-agent CLI and optional embedded console API. Useful, but Company OS work should prefer `hsm_console` unless explicitly personal-agent scoped. |
| `src/bin/integrated_agent.rs`, `src/bin/teamd.rs`, `src/bin/conductord.rs`, `src/bin/agentd.rs` | Alternate/historical agent runtimes. |
| `web/` top-level dashboard | Older Next dashboard separate from `web/company-console`. |
| `web_interface/` | Static/media-oriented web artifacts. |
| `documentation/reports/` | Historical reports. Check dates and current code before treating claims as true. |

## Submodules and adjacent products

| Path | Role |
|------|------|
| `company-os-sdk/` | Tracked submodule for Python/TypeScript SDKs and OpenAPI contract. |
| `services/statica/` | Tracked submodule for Statica. Treat as adjacent product/source, not the Company OS backend. |
| `services/agent-chat-harness/`, `services/claude-harness/`, `services/executor/` | Node services that support harness and executor lanes. |

## Artifact and generated-output zones

These should not define product behavior. Prefer gitignore/cleanup over adding
new checked-in data here.

| Path or pattern | Notes |
|-----------------|-------|
| `target/` | Rust build output. |
| `node_modules/`, `.next/`, `dist/` | JavaScript build/dependency output. |
| `runs/`, `jobs/`, `.meta-harness/`, `meta_harness_runs/` | Eval, Harbor, and meta-harness outputs. |
| `experiments_*`, `experiments/` | Experiment result directories. |
| `*.bincode`, `*.sst`, `*.duckdb`, runtime `data/` files | Local runtime state unless explicitly documented otherwise. |
| Rendered media such as `CompanyConsoleAd.mp4` | Marketing/demo artifacts; source lives under `web/remotion-company-console-ad/`. |

## Rule of thumb

When changing product behavior, start from:

```text
hsm_console -> src/company_os -> migrations -> web/company-console -> hsm_daemon
```

When changing learning/eval behavior, make the output reviewable first, then
promote it through Company OS governance before letting workers consume it.
