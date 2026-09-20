# Leaner core, more plugins — what `hsm_console` bundles today and what can leave

> **Archival evidence.** This audit describes the 2026-09-17 dirty worktree and cited commit state, not the current product or release status. Regenerate it before using it for a live decision.

Audit date: 2026-09-17. Branch `fix/company-os-fixture-isolation` at `9de09763`
plus the uncommitted working tree. Read-only inspection; nothing was built or
benchmarked in this session (see §7 for what is measured vs. inferred). The
first implementation slice (feature scaffolding) is recorded in
`docs/company-os/PLUGIN_RING.md`.

## TL;DR

1. There are already **two agents**. `hsm_agent` (`crates/hsm-agent-cli`, ~20k
   lines across the `hsm-agent-*` crates, own release workflow, links nothing
   from the monolith) is lean. `hsm_console` — the Company OS product that the
   Docker image ships — links the whole 692k-line root crate and is the thing
   to slim.
2. `hsm_console` mounts **145 sub-routers / 705 routes unconditionally**
   (`src/company_os/http_api.rs` has zero `cfg` gates) and registers **139
   tools in one function** (`src/tools/mod.rs::register_all_tools`). The
   product image builds with a single feature (`otlp-telemetry`), so every
   `[features]` seam that existed gated *legacy* code, not product breadth.
3. **81 `company_os` modules / ~177k lines / 288 routes are plugin-shaped**
   (§3): external-system integrations, advisory/analytics layers that own no
   authority, and alternate execution lanes. Roughly **90 of the 139 tools** are
   external-boundary or pure-utility wrappers that belong behind MCP — and the
   `company_*` tools are already HTTP clients of the console API (64 HTTP call
   sites in `company_os_tools.rs` vs 4 in-process references), i.e. they are
   MCP-shaped today.
4. **Six plugin seams exist and none ships an out-of-tree plugin.** The litmus
   failure: `hsm_extension_stdio` — the "extension process" — links
   `hyper_stigmergy` and re-registers all 139 tools
   (`src/bin/hsm_extension_stdio.rs`); the dependency-light `hsm-extension-sdk`
   has no consumer outside the in-tree WASI broker. The only in-process plugin
   runtime (`wasi-plugins`) is compiled *out* of the shipped binary.
5. Recommended order (§4): (A) feature-gate the ring-2 route families and add a
   core-only CI build — cheapest, immediate; (B) move the external-boundary
   tools to MCP stdio connectors, platform-signed and pre-promoted; (C) prove
   the extension SDK with one reference plugin that does **not** link the
   monolith; then (D) extract families into crates the way `company-os-core`
   was extracted. Measure binary `.text` and `check --tests` memory before and
   after each step.

## 1. What is bundled today

### 1.1 The shipped artifact

| Layer | Evidence |
|---|---|
| Binary | `hsm_console` built with `cargo build --release --bin hsm_console --features otlp-telemetry`, `CARGO_BUILD_JOBS=1` "to keep the release build within the memory envelope" (`infrastructure/docker/Dockerfile`). Last measured release binary: 65.9 MiB, 35.9 MiB `.text`, **67% first-party**; all 784 dependency crates together are smaller than the root crate (memory: binary bloat profile, 2026-08-06). |
| Root crate | `src/` = 692,220 lines; `src/company_os/` = 445,812 lines in 312 modules; `src/tools/` = 43k; `src/harness/` = 23k. Extracted crates total ~85k lines, of which `company-os-core` is 24.7k. |
| Research/legacy still in the lib | 81 root-level modules (`hyper_stigmergy`, `council`, `lcm`, `mirofish`, `kuramoto`, `prolog_engine`, `consensus`, `federation`, `dks`, `personal/` …) = 93.6k lines. Only ~10k of that is behind a feature (`legacy-roodb`, `paperclip-experiments`, `ollama-provider`, `email-imap`, `tui-surfaces`); the `research-tools` feature gates **binaries only**, not modules. `hsm_console` reaches into this ring for `/api/console/graph/hypergraph` and `/api/architecture`. |
| Routes | 145 `merge(...)` calls in `company_os::router()`; 142 distinct modules mount a router; 705 `.route(` sites. No `#[cfg]` in the router. |
| Tools | 139 registrations in `register_all_tools`; the model sees at most `MAX_MODEL_VISIBLE_TOOLS = 40` (`crates/hsm-agent-tools/src/lib.rs`), so the other ~100 are compiled, registered, and hidden — not absent. |
| Every other binary pays too | `hsm_daemon`, `hsm_extension_stdio`, `hsm_creds`, `hsm_company_os_migrate`, `hsm_vcs_broker`, the eval family — all `use hyper_stigmergy::…`, so each link pulls the 446k-line `company_os` tree. Previously measured: root `check --tests` ≈ 7 GiB; lib-test link floor ≈ 24 GiB (memory index). |
| Image payload | `hsm_console` + Next console (46 runtime deps, 81 pages, 47 API routes) + `rtk` + `postgresql-client` + `git` + `config/ schemas/ skills/ templates/ company-files/ agent_tools/ migrations/` (~13 MiB of data; not the problem). |

### 1.2 Six plugin seams, zero out-of-tree plugins

| Seam | Where | State |
|---|---|---|
| Cargo features | `Cargo.toml` `[features]`: `legacy-roodb`, `ollama-provider`, `tui-surfaces`, `email-imap`, `discord-gateway`, `telegram-gateway`, `wasi-plugins`, `wasm-tools`, `python-ffi`, `lbug`, `asupersync-runtime`, `paperclip-experiments`, `research-tools`, `s3-object-storage`, `otlp-telemetry` | All gate legacy/experimental code. Before this audit no product family (flywheel, review, decision, scenario, VCS, …) had a feature. |
| Universal extension contract | `docs/company-os/UNIVERSAL_EXTENSION_CONTRACT.md`, `crates/hsm-api-contract/src/extension.rs`, 11 JSON schemas, `company_os::extension_{platform,transport,registry,trust,rollout,effects,host_dispatch,wasi_broker}` (~14k lines) | Host side is built (in-process, WASI, stdio, HTTP, WS). Registry says installation "remains `staged`". |
| `hsm-extension-sdk` | `crates/hsm-extension-sdk` (633 lines, deps: serde/serde_json/uuid) | Consumers: `extension_wasi_broker.rs`, the WASI runtime, its own conformance test. **No plugin uses it.** |
| `hsm-extension-wasi-runtime` | optional, feature `wasi-plugins` (Wasmtime) | Not in the product build (`default = []`, image passes only `otlp-telemetry`). |
| MCP registry | `company_os::mcp_registry` (`company_mcp_connectors`, stdio or streamable-HTTP, `unvetted → promoted` tool rows), executed via `company_tool_call` → `integration_executor` → `execute_prepared_registry_tool`; kernel also has `hsm-agent-tools::mcp_host` | Real and governed. This is the working plugin path for *tools* today — but the 139 built-ins bypass it. |
| Personal plugin manifests | `coder_assistant::plugin_lifecycle::PluginManager` + `tools::mcp_bridge` (Hermes-style HTTP MCP manifests) | Second, older MCP plugin path; personal-agent lineage. |
| Content packs / shared packages | `packs/`, `pack_registry`, `shared_packages` (metadata-only by design), `skills/`, `templates/` | Working for content; explicitly "not a second plugin runtime". |
| `tools/omp-extensions` | TypeScript extensions for the Oh-My-Pi harness | Plugin-shaped, but for a different host. |

The fragmentation is itself a cost: an integrator has no single answer to "how
do I add a capability without patching `src/company_os/`", and the one binary
that claims to be an extension process is the monolith wearing a different hat.

## 2. Target shape: three rings

```text
R0  kernel        hsm-agent-core / runtime / tools / transport / context / hsm-core / hsm-api-contract
                  (exists; ~20k lines; ships as `hsm_agent`)
R1  Company OS    identity, tenancy, tasks, runs, agents, admission, receipts/ledger, memory,
    core          tool registry + MCP registry + extension host, workspaces/files, policy,
                  migrations, onboarding, ops, models, skills, context, traces, work packages
                  (today ~269k lines incl. unclassified — the honest core is smaller; see §3.4)
R2  plugin ring   everything in §3: talks to R1 only through the extension contract
                  (capability token → host → governed command → receipt) or MCP
```

Rule for the boundary, taken from the contract that already exists: a plugin
"cannot receive direct Postgres access or bypass Company OS identity, tenant
policy, admission, receipts, or primary-ledger settlement". Anything that owns
admission, receipts, or a primary ledger stays R1. Anything that *reads* ledgers
and *proposes*, or that *wraps an external system*, is R2.

## 3. The cut list (evidence-based)

Lines/routes come from `src/company_os/mod.rs` module declarations and `.route(`
counts; "routers merged" = mounted from `company_os::router()`.

| Ring | Family | Modules (`src/company_os/`) | Lines | Routes | Routers merged |
|---|---|---|---:|---:|---:|
| R2a | Desktop / browser / device control | `desktop_control`, `web_run_api` | 2,543 | 6 | 2 |
| R2a | OpenAPI + OAuth connectors | `openapi_connector`, `connector_oauth` | 4,420 | 8 | 2 |
| R2a | Passkeys (webauthn-rs) | `webauthn_api` | 1,339 | 4 | 1 |
| R2a | Fleet telemetry | `fleet_telemetry` | 459 | 2 | 1 |
| R2a | Email control plane | `email_control_plane`, `customer_intake` | 1,373 | 5 | 2 |
| R2a | Beads (br/bv) bridge | `bead_outbox`, `bead_correlation` | 4,781 | 13 | 2 |
| R2a | External adapters / Hermes / executor bridge | `external_adapter`, `adapter_protocol`, `executor_bridge`, `gateway`, `trigger_delivery` | 10,413 | 19 | 5 |
| R2a | VCS broker (git/jj) | `vcs_broker`, `vcs_backend`, `vcs_workspace_ledger`, `vcs_rewind` | 24,518 | 2 | 1 |
| R2b | Flywheel | `flywheel_selector`, `flywheel_dynamics`, `flywheel_calibration`, `flywheel_context` | 19,545 | 17 | 4 |
| R2b | Self-improvement / promotion | `self_improvement`, `trace_skill_promotion`, `store_promotion`, `promotion_registry`, `context_map_promotion`, `improvement_episodes_http`, `quality_ratchet`, `dsh_adaptation_catalog` | 17,439 | 41 | 8 |
| R2b | Review intelligence | `review_delivery_store`, `review_artifacts`, `review_calibration_store`, `review_intelligence`, `review_maps`, `review_readiness_store`, `review_annotation_store` | 12,663 | 28 | 6 |
| R2b | Decision calibration | `decision_calibration`, `decision_episodes_http`, `decision_outcomes_http`, `decision_action_bindings_http` | 2,694 | 10 | 4 |
| R2b | Scenario lab / resilience / navigator / economics | `scenario_lab`, `company_resilience`, `company_navigator`, `workflow_economics`, `outcome_radar`, `outcome_quality` | 29,147 | 28 | 5 |
| R2b | Demos, radars, dashboards | `paperclip_parity`, `investor_demo`, `dead_star`, `sentinel`, `intelligence_signals`, `intelligence_operator`, `goal_graph`, `risk_posture`, `handoff_brief`, `ccir_registry`, `board`, `business_data`, `governed_analytics`, `db_intelligence`, `gepa_service`, `eval_packs`, `production_readiness`, `diagnostics_store`, `reading_store`, `company_search` | 18,460 | 79 | 20 |
| R2c | RLM / code-mode / TTSR lanes | `rlm_tools_bridge`, `rlm_repl`, `code_mode_driver`, `code_mode_session`, `ttsr_runtime`, `ttsr` | 10,961 | 5 | 2 |
| R2c | Fork / trace-router / HITL / validation / delegation | `run_fork_execution`, `run_fork`, `trace_router`, `hitl_scheduler`, `validation_broker`, `subagent_delegation`, `replanner` | 16,195 | 21 | 4 |
| | **Ring 2 total** | 81 modules | **176,950** | **288** | **69** |

Plus the research/legacy ring outside `company_os` (§1.1): ~85k unconditional
lines that no product route needs except two console graph endpoints.

The feature scaffolding (`PLUGIN_RING.md`) encodes a slightly narrower ring:
`eval_packs`, `production_readiness`, `diagnostics_store`, `reading_store`,
`company_search`, `governed_analytics` (ops/eval/analytics-profile surfaces)
and `subagent_delegation`, `replanner` (worker composition, no router) are
left in the core until a compile-backed pass argues them out.

### 3.1 R2a — external-system integrations → plugin by transport

These wrap something outside the process (a browser, a desktop, git, Beads,
an OAuth provider, a passkey authenticator, a telemetry collector). They are
the cleanest cuts because the boundary already exists as a socket, a child
process, or an HTTP call, and the contract's effect classes
(`external_mutation`, `communication_effect`, `identity_or_permission_change`)
were written for exactly them.

- **VCS broker** (24.5k lines) already runs as its own daemon
  (`hsm_vcs_broker`, `hsm_vcs_broker_supervisor`) and the catalog says it
  "remains outside the agent kernel". It only needs to stop being *compiled
  into* `hsm_console`: the broker crate should depend on the contract, not on
  `hyper_stigmergy`.
- **webauthn_api** is the sole consumer of `webauthn-rs` (7 files) and one of
  two of `openssl`. A `passkeys` feature removes a whole crypto stack from the
  default link once the module is gated (it is referenced from `http_tasks`
  ×7 and `workspace_catalog` ×4, so it needs a seam first).
- **Beads bridge**: `br` is already governed through `scripts/br-governed.mjs`;
  the Rust outbox/correlation is a second implementation of the same
  boundary.
- **Desktop control / web-run**: the highest-privilege surface in the binary
  (`libc` in 15 `company_os` files, mostly here and in the sandbox). An
  operator who runs a headless Company OS should not ship it at all.

### 3.2 R2b — advisory/analytics layers → plugin by effect class

Flywheel, review intelligence, decision calibration, self-improvement,
scenario lab, resilience, navigator, economics, dead-star, sentinel, radars,
investor demo, paperclip parity: ~100k lines, 203 routes. They read
ledgers/traces/receipts and produce scores, proposals, or dashboards; the
authority to *act* stays with tasks/runs/admission in R1. That is the
`read_only` + proposal shape the extension contract already supports, and
`trace-to-skill-promotion-contract.md` already frames promotion as a reviewed
proposal rather than a direct write.

Two of these families are also the largest single modules in the product:
`flywheel_selector/` (12k + 2.2k) and `workflow_economics/` (8.9k). Gating them
is the biggest per-feature compile-time win available.

### 3.3 R2c — alternate execution lanes → plugin by adapter

RLM REPL, code mode, TTSR, fork, trace router, HITL scheduler: each is an
*alternate way to run a turn*, selected by `execution-profiles.md`. The
profile mechanism already tolerates a lane being absent ("Deep code — needs
`HSM_EXECUTOR_URL`", `execution_profile_blocked` when a backend is missing).
The lanes need only be compiled out when absent, not just refused at runtime.

### 3.4 What stays R1 (and is still too big)

`http_worker` (16.6k), `http_tasks` (9.2k), `http_ops` (8.5k),
`work_package_api` (7.2k), `http_companies` (5.8k), `execution_controller`
(5.4k), `coding_worker_runtime` (5.3k), `workspace_catalog` (5.3k),
`agent_runs` (5k), `workflow_frames` (4.9k), `agent_channel` (4.7k),
`control_plane` (4.2k), `tool_catalog` (3.8k), `mcp_registry` (3.4k),
`agents` (3.3k), `admission_control` (3.2k), `extension_*` (~14k). That is the
honest core: ~270k lines including tests. It is not lean, but it is the part
where "less bundling" means crate extraction (the Gate 5 pattern), not plugins.

### 3.5 Tools: 139 registered, ~45 core

| Group | Count | Where it should live |
|---|---:|---|
| Browser / desktop / OCR / web search / scrape / HTTP / webhook / Apple container | 19 | MCP stdio connector(s), platform-signed |
| Git (`GitStatus` … `GitClone`) | 10 | The VCS broker plugin (it already owns governed mutation) or an MCP connector |
| Pure utilities (calculator, stats, units, hash, uuid, datetime, text ×9, json/csv/base64/url/markdown, system info, process list, disk, archive) | 32 | One MCP "utility" server, or code mode (`hsm-agent-tools::code_mode` exists for exactly this) |
| RLM / prediction | 3 | R2c lane plugin / research ring |
| Workflow / daemon / validation / scenario / decision / persona / wideband | 26 | Their R2 family (they are HTTP clients of that family's routes) |
| File / shell / edit / task / memory / mail / command / discovery / schema | ~45 | R1 |

The governance seam for moving a tool out is already there: platform built-in
MCP connectors carry `company_id IS NULL`; promoted tools are enforced by
`tool_catalog.rs` (`refuse_unpromoted_tool`) and executed through
`integration_executor`. What is missing is **platform-signed, digest-pinned
connectors that are promoted on install**, so that moving `browser_navigate`
out of the binary does not turn it into an `unvetted`, `propose_only` tool.
ADR 0001 (TypeScript owns MCP tool identity/behavior; the result envelope is
shared) already decided where those definitions live.

### 3.6 Dependencies that fall out with the cuts

| Crate | Used by (lib files) | Falls out with |
|---|---|---|
| `webauthn-rs`, half of `openssl` | 7 / 2, all `company_os` | passkeys feature (module-level) |
| `sqlparser` | 1 | governed analytics / schema catalog SQL path (check before cutting; `CompanySqlQueryTool` is core) |
| `nalgebra`, `rand_distr` | `hyper_stigmergy.rs`, `hypergraph.rs` | research ring |
| `prometheus` | `observability.rs`, `control_loop_metrics.rs` | metrics endpoint feature (OTLP is already optional) |
| `zip` | `api/`, one `company_os` | archive tools → utility MCP |
| `hermes-bridge` | `personal/` only | already legacy; make optional |
| `tokio-tungstenite` | `src/main.rs` only | legacy binary; make optional now |
| `rusqlite` (bundled C build) | `eval/` ×3, `creds/` ×2, `persistence/` | eval family + credential vault |
| `bincode`, `ron` | research stores, `architecture_blueprint` | research ring |
| `hsm-agent-tools` `features = ["full"]` | root | narrow to what R1 composes once tools leave |

### 3.7 Inbound coupling per family (what module-level gating has to cut)

Static count of references to each family from files outside it (test files
included in the count, listed separately). Families whose only inbound edge is
the router merge are gateable at module level with no seam work.

| Family | Inbound files (tests) | Non-test R1 seams to cut before `#[cfg]` on the `mod` line |
|---|---:|---|
| flywheel | 6 (4) | `admission_control.rs` ×2 (`flywheel_selector`) |
| decision-calibration | 2 (0) | `improvement_episodes_http.rs` ×5 (cross-family: self-improvement → decision) |
| scenario-lab | 7 (0) | `http_ops.rs` ×12 (`company_resilience`), `http_companies.rs` ×2, `run_story.rs` ×17 (`outcome_quality`), `capability_home.rs` ×1 (`company_navigator`), `tools/company_os_tools.rs` ×10 (`workflow_economics`), `bin/economics_backfill.rs` |
| review-intelligence | 10 (3) | `vcs_broker.rs` ×8 (`review_artifacts`), `reading_store.rs`, `review_manifest.rs`, `reading_generation.rs`, `governed_diff_review.rs`, `dsh_adaptation_catalog.rs` |
| passkeys | 6 (0) | `http_tasks.rs` ×7, `workspace_catalog.rs` ×4, `dsh_adaptation_catalog.rs` ×2, `extension_policy.rs` ×2, `hitl_scheduler.rs` ×1 |
| desktop-control | 3 (0) | `bin/hsm_console.rs` (adapter registration), `agent_runs.rs` ×1 |
| fleet-telemetry | 3 (0) | `bin/hsm_console.rs` (heartbeat), `http_ops.rs` ×1 |
| email-control-plane | 3 (0) | `gateway.rs` ×2, `http_ops.rs` ×1 |
| openapi-connectors | 8 (0) | `credential_service.rs` ×4, `external_adapter.rs` ×2, `extension_host_dispatch.rs`, `integration_executor.rs`, `connectors.rs`, `http_ops.rs`, `review_delivery_store/connector.rs` |
| self-improvement | 22 (1) | many; audit with the compiler |
| vcs-broker | 20 (3) | 4 binaries + worker/workspace call sites; audit with the compiler |
| beads-bridge | 32 (16) | `bin/hsm_console.rs` + worker call sites |
| external-adapters | 81 (9) | deeply woven into worker dispatch — last to move |
| radars | 39 (4) | `personal/`, `paperclip/`, `intelligence_*` consumers |
| execution-lanes | 51 (3) | worker dispatch; profile-selected |

## 4. Recommended sequence

Each step is independently shippable and measurable. Do not start with crate
extraction; start with the gates, because they are cheap and they tell you
whether the boundaries are real.

### A. Feature-gate the ring-2 families — **scaffolding landed 2026-09-17**

- One Cargo feature per family, aggregated by `full`, which is now the
  default; `--no-default-features` is the core-only composition. Routers are
  mounted through `company_os::http_api::families`, tool registrations and
  boot hooks carry `#[cfg(feature)]`. Modules are still compiled in every
  configuration — the module-level `#[cfg]` (the compile-time win) needs the
  seams in §3.7 cut with a compiler available.
- Contract: `scripts/plugin-ring-contract.test.mjs`; CI:
  `core-only-composition` job in `company-os.yml`.
- Measure once a builder is available: `cargo bloat --release --bin hsm_console`
  and `/usr/bin/time -l` on `check --tests` for `full` vs. core.

### B. External-boundary tools → MCP stdio connectors (1–2 weeks)

- Start with the browser family (8 `Browser*` + `BrowserUseRun` +
  `BaseLayerBrowserSession` + `CompanyBrowserSnapshotCapture`): it already
  drives an external process, and it is the group operators most often want
  *absent* on a server.
- Ship it as a platform connector row (`company_id IS NULL`) with a pinned
  digest, promoted at install by the same migration/bootstrap that seeds the
  catalog — never by advertisement.
- Keep `company_tool_call` as the model-facing bridge (it already exists and
  is governed); do not add a second in-process registration path.

### C. One reference plugin against `hsm-extension-sdk` only (1 week, the litmus test)

- A stdio extension whose `Cargo.toml` depends on `hsm-extension-sdk` and
  nothing from `hyper_stigmergy`, exercising `Initialize → Negotiate → Invoke
  → Finalize` against `extension_transport::run_stdio_transport_io` with a
  `read_only` capability (e.g. re-implement `handoff_brief`, 392 lines).
- Until this exists, "extensions" is a host without guests. Once it exists,
  `hsm_extension_stdio` should be deleted or rewritten to link the SDK.

### D. Move a ring-2 family into a crate (repeat)

- Flywheel first (19.5k lines, 4 routers, one R1 seam). Pattern is the Gate 5
  extraction: crate depends on `company-os-core` + `hsm-api-contract`, root
  crate re-exports for compatibility, `scripts/runtime-inventory-contract.mjs`
  enforces direction.

### E. Console follows the server

The Console has 81 pages and does not read the server's `api-catalog`
(`http_companies.rs` `company_os_api_catalog_endpoints` is a static literal;
no fetch of it in `web/company-console/app/lib`). A lean server needs the UI to
hide pages for absent families: one `GET /api/company/capabilities` derived
from the compiled features + installed extensions/connectors, consumed once by
the nav. Without this, a core-only server 404s pages the Console still shows.

## 5. Guardrails that must survive every step

- Admission and receipts stay host-owned; a plugin never gets a pool
  (`UNIVERSAL_EXTENSION_CONTRACT.md` §Boundary). Any new lock-taking route
  stays in `HANDLER_OWNED_ADMISSION_ROUTES`.
- The tool registry fails closed on unknown names; a tool that moves to MCP
  must be removed from the `read_only` arm in `tools/mod.rs`, not left as a
  phantom permission.
- MCP promotion gates (`unvetted → promoted`, receipted) apply to platform
  connectors too — pre-promotion must be a bootstrap mutation with a receipt,
  not a bypass.
- Credential boundary: no plugin process receives secret values; `env_refs`
  only (already the MCP registry rule).
- `MAX_MODEL_VISIBLE_TOOLS = 40` is a ceiling on disclosure, not a reason to
  keep 139 compiled in.

## 6. What this does *not* recommend

- Re-litigating the kernel/WASM decision (`hsm-2cu`, won't-do) — R0 is fine.
- A second plugin runtime. The contract, the SDK, the MCP registry, and Cargo
  features are enough; the problem is that no product family uses them.
- Cutting R1 by plugins. `http_worker`/`http_tasks`/`admission_control` need
  crate extraction under the existing `hsm-th1` program, not extension
  boundaries.

## 7. Evidence and limits

Measured in this session (read-only): line counts (python over `src/`),
`merge(` and `.route(` counts in `company_os::router()`, `registry.register(`
count in `register_all_tools`, per-crate `use` sites across `src/`, feature
list and `[[bin]]` gates in `Cargo.toml`, Dockerfile build flags and image
payload, SDK consumers (`grep hsm_extension_sdk`), `hsm_agent` release job,
static inbound-reference counts per family (§3.7), HTTP-vs-in-process call
sites in `src/tools/company_os_tools.rs`.

Carried from earlier sessions (not re-measured): 65.9 MiB release binary /
67% first-party / ~5 MiB axum monomorphization (2026-08-06 `cargo bloat`);
~7 GiB for root `check --tests`; ~24 GiB lib-test link floor.

Not done: no build, no `cargo bloat`, no test run, no runtime probe (the
workstation had ~1 GB of disk free). The ring assignments in §3 are a judgment
over module names, sizes, route counts, and the docs' own effect-class
language.

Reproduce the counts:

```bash
awk '/^pub fn router\(\)/,/^}/' src/company_os/http_api.rs | grep -c 'merge('
```

```bash
awk '/^pub fn register_all_tools/,/^}/' src/tools/mod.rs | grep -c 'registry.register('
```
