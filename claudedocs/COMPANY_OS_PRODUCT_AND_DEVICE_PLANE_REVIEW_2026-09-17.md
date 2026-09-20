# Company OS — what it is, what it can do, how the code is laid out, and a review of the device-plane catalog (items 496–555)

> **Archival evidence.** This review describes the 2026-09-17 dirty worktree and cited commit state, not the current product or release status. Regenerate it before using it for a live decision.

**Date:** 2026-09-17
**Tree:** `/Users/cno/hyper-stigmergic-morphogenesisII`, branch `fix/company-os-fixture-isolation`, HEAD `b311988d`, dirty (30 modified, 10 untracked paths)
**Mode:** read-only inspection plus test execution. No repository file was changed other than this report. The untracked `crates/companyos-device/`, `packaging/`, `native/companyos_desktop/`, `docs/companyos-device/` scaffold belongs to the Codex session; it was not staged, edited, or deleted.
**Executed here:** `cargo test -p companyos-device` (15/15), `swift test` (2/2), `node --test scripts/companyos-device-contract.test.mjs` (4/4), a live daemon session with the real `claude` 2.1.220 binary, two `curl` probes. Everything else below is read from code or from the 2026-09-16 gate run (`claudedocs/MARKET_READINESS_AND_CAPABILITY_REVIEW_2026-09-16.md`).

---

## 0. The answer in five lines

1. **Company OS is a local-first operating system for delegated work.** A company and its agents are authored once; every task an agent does runs through one turn runtime, lands in a Postgres ledger as receipts, and is operated from a web console. Governance (who may do what, with what budget, needing whose approval) is enforced at admission and re-checked at every side effect — it is not a chat wrapper.
2. **The platform (catalog items 1–495) is real, large, and mostly live** — 42 "Live" / 10 "Partial" / 7 "Gap" rows in the system map, 419k governance events and 1,725 successful runs in the shared DB — but **nothing is release-supported yet**: `supported-capabilities.json` says `releaseGate: "blocked"`, 13 of 17 capabilities are `must-prove`, and yesterday's market-readiness gate was 6/20.
3. **The device plane (items 496–555) is a 3,900-line Phase-0 scaffold**, cleanly written and honestly self-describing, that the catalog wording overstates. Of 60 items: **11 built and tested, 12 built but unverified or vacuously true, 14 partial, 4 contract-only, 2 honest stubs, 17 absent** (§3.2) — fewer than half have code behind them that does what the item says. The one thing an employee would actually do — attach an interactive Claude Code session — **exits with an error in four seconds** because the runner uses pipes, not a PTY (§3.3 F6).
4. **The scaffold contradicts a founder-adopted decision.** It introduces a third product identity (`companyos`, `com.companyos.*`, `get.companyos.app`), and an uncommitted edit to `docs/company-os/CANONICAL_PRODUCT_PATH.md` *replaces* the ADR-0004 Zeron desktop row with this crate and deletes the "GPUiX abandoned" row. Both installers write `~/Applications/Company OS.app`. This must be reverted or re-decided before anything is committed (§3.3 F1–F2).
5. **The "two bars" verdict:** bar 1 (Console → ledger → native worker loop) is unchanged by this work and remains live-but-unreleased; bar 2 (install → enroll → attach → offline → governed) holds on **one of five legs** (offline/local). Install has no release, key, or domain; enroll is a stub by design; attach is one-shot only; there is zero server-side integration.

---

## 1. What Company OS is — for someone who has never seen it

### 1.1 The spine

> one authored company/agent surface → one turn runtime → Postgres Company OS ledger → console

| Stage | What it means in practice | Where it lives |
|---|---|---|
| **Authored company/agent surface** | You describe a company once — a Passport industry pack (`starter_roster` + `first_task`) or an on-disk pack (`agents/*/AGENTS.md`, `skills/**/SKILL.md`) — and it becomes rows: companies, agents/personas, goals, tasks. | `config/company-passport-industry-packs.v1.json`, `src/company_os/http_company_passport.rs`, `src/company_os/agents.rs`, `src/company_os/paperclip_import.rs` |
| **One turn runtime** | One dependency-light kernel owns an agent turn (model call → tool calls → outcome). Company OS drives it through a runtime session from the execute-worker path. | `Turn`/`TurnExecutor` in `crates/hsm-agent-core`, `RuntimeSession` in `crates/hsm-agent-runtime`, `src/company_os/http_worker.rs` |
| **Postgres ledger** | The only world model. Every mutation takes the company authority lock in its own transaction and commits *with its receipt or not at all*. Append-only, Ed25519-signed governance events. | `migrations/` (430), `lock_mutation_authority_tx`, `record_governed_receipt_tx` |
| **Console** | `hsm_console` serves the ledger over HTTP; the Next.js Company Console reads and acts through that API only. | `src/bin/hsm_console.rs`, `web/company-console/app` (81 pages, 73 under `/workspace`) |

### 1.2 What it can do today

Grouped by the system map (`docs/company-os/TASK_OS_SYSTEM_MAP.md`, 42 Live / 10 Partial / 7 Gap). "Live" = product path exists and is treated as supported in this repo; it does **not** mean release-evidenced.

**Run delegated work, governed.**
- Create companies, goals, projects, tasks; assign ownership/DRI with org-chart bounds (`company_os:assignments` is a distinct authority — upward/sideways assignment is refused); checkout/release, handoffs, SLAs, follow-ups. *Live.*
- Agent Chat routes substantive requests into task/worker execution and streams progress; it is not a disconnected chatbot. *Live.*
- Native ReAct worker: uses Company OS tools, creates run records, emits evidence, captures the terminal outcome, produces artifact-shaped outputs, feeds grading/promotion gates. Work modes: `research_brief`, `repo_diagnosis`, `decision_memo`, `document_extract`, `task_plan`, `direct_answer`. *Live.*
- Every request crosses: authenticated ingress → governance (identity, tenant, scope, policy, approval) → **admission** (capacity, budget, risk, capabilities, leases) → execution → **governed effect seam** (re-validates scope/policy/lease/input digest at the point of effect) → **receipt** (prepared → committed → verified/reconcile). The mutation-auth inventory is a CI gate: 462 mutating routes, 411 principal-guarded, 316 through central admission, 69 classified exceptions; an unclassified new route fails the release.
- Sealed run budgets with fail-safe ceilings (32 model requests, 48 provider attempts, 128 tool calls, 1M tokens, 30 min, 8 subagents, depth 3, USD 25/run); spend ceilings USD 25/day, 250/month by default; LLM kill switch. Model-authored `code_execution` always needs human approval. *Live, with one known hole:* Console chat calls `/runtime/v1/chat/completions` outside `enter_company_llm_scope`, so those ceilings do not protect that path (GTM review B-item, still open).

**Remember and retrieve.**
- Shared company memory with scoped writes, admission receipts (125k rows), conflict detection, quarantine holds, search and `llm-context` rehydration so an agent recovers from the ledger rather than a session. *Live.*
- Workspace/document catalog, ColGREP-style code retrieval, skills loaded from `./skills` with progressive disclosure. *Live.*

**Prove what happened.**
- Receipts in append-only tables: `governance_events` 419,148 · `company_memory_admission_receipts` 125,223 · `spend_events` 3,526 · `llm_gateway_events` 2,696 · terminal-settlement receipts · passport receipts. Runs: 1,725 success / 831 error / 441 cancelled / 57 running (known lease-less zombies) over 139 companies.
- Agent traces: one OTel trace per run (root `invoke_agent`, `chat <model>`, `execute_tool` spans; scalar allow-listed columns only, never prompts/tool I/O) projected to OpenSearch as a lossy, rebuildable view; live SSE trace stream while a run is active; `company_os_trace_query` MCP tool. *Live; verified once in a colima VM, not running today.*
- Endpoint-security telemetry (opt-in osquery-class detection of what a worker caused on the host). *Live, opt-in.*

**Improve itself, gated.**
- Self-improvement loop: capture run failures → generate prompt/tool-description/skill candidates → replay-gate on frozen traces → apply (manual by default; autonomous only behind two env flags) → measure → rollback. In the DB: 712 failures captured, 163 proposals, 155 `replay_failed`, 2 passed, 6 applied — the gate rejects 95 %, which is the conservative intent, not proof of improvement. *Live, conservative.*
- Trace-to-skill promotion (three matching successes → exact rerun → attributable regression eval → verifier approval → `company_skills`). *Partial, human-gated.*
- Model governance: adopting a model that regresses the company's evals is blocked; the active model is a ledger row, not a config file. *Live.*
- Eval packs, decision calibration, quality review surfaces in the Console. *Live/Partial.*

**Connect to the outside.**
- Connectors with OAuth PKCE (Outlook/Gmail…), credential digests in the ledger, secret bytes never in canonical history. *Live.*
- MCP server exposing `company_*` tools (tasks, memory, tool catalog, run events, traces, approvals, Passport) to Claude Code, Codex, Cursor, Windsurf, Gemini, generic hosts (`connect <host>` in `services/company-os-mcp-server`). *Live in-tree; npm package unpublished as of 2026-09-16.*
- Vendor-CLI lane: Claude Code / Codex / Gemini run *as governed children* of Company OS (read-only clone, tools only via the executor's MCP, single vault credential). *Live in code, lab-tested.*
- Desktop (ADR 0004): the Zeron-based native GPUI `company-os-desktop` — Passport, connectors, provider broker (no direct-provider mode), macOS computer control via a pinned helper. *Present, unsigned, unpublished.*
- Fleet telemetry: opt-in `hsm.telemetry.v1` heartbeat, collector ingest `POST /api/company/telemetry/v1/ingest`, `/workspace/fleet`. *Committed 2ee8d93d.*

**Operate.**
- One-command local up (`bash scripts/company-os-up.sh`), sacred-loop proof suite, market-readiness gate (20 steps), red-squigglies drift guard, Beads ledger for work items, papercuts. *Live.*
- Console routes: Start, Dashboard, Tasks, Inbox/Approvals, Agents, Quality, Hire, Models, Costs, My Work, Trust trail, Automations, Guardrails, Workflows, Council, Playbooks, Marketplace, Connectors, Intelligence, Graph, Fleet, Diagnostics, Settings (+ lab routes: GEPA, promotions, dynamic plans, trace router).

### 1.3 How someone reaches it today

| Path | State (2026-09-17) |
|---|---|
| `curl -fsSL https://raw.githubusercontent.com/HSM-II/company-os-install/main/install.sh \| bash` — Docker companion stack | **Live** (HTTP 200 today). Image CI pipeline was fixed 2026-09-17; ghcr package visibility not re-verified today. |
| `.mcp.json` in a checkout → `company_*` tools in Claude Code/Codex | Works locally when the API on `:3847` is up. |
| `npx @hsm/company-os-mcp-server connect claude\|codex\|cursor\|windsurf\|gemini` | Code complete, 147/147 package tests; **unpublished** (needs `NPM_TOKEN`). |
| Company OS Desktop (`Company OS.dmg`) | **Unpublished**, ad-hoc signed, no notarization (ADR 0004 names this, not a shell port, as the blocker). |
| Source dev (`bash scripts/company-os-up.sh`) | Works; developer path, not onboarding. |
| Employee device plane (`companyos` CLI / daemon) | **Not installable by anyone** — see §3. |

### 1.4 What it is not (in its own words, and by evidence)

- Not a hosted SaaS by itself; not "agents run your whole company unsupervised"; not full Paperclip parity (system map).
- Not release-supported: 0 of 17 capabilities are `release-supported`; 9 maturity gates have 0/9 evidence; eval release matrix and Velora lighthouse results have never been produced; Rust test suite has not executed since the AG-1..AG-6 / B-02..B-09 fixes (24 GiB link floor vs. 16 GiB free).
- Not measured in production: LLM Prometheus counters increment zero times, `AlertManager::send_alert` has no caller, no request id crosses Console→Rust (B-12 open).

---

## 2. Code structure — how to find your way, and what makes it hard to maintain

### 2.1 Map

```
hyper-stigmergic-morphogenesisII/
├── src/                          root crate `hsm` — the platform
│   ├── bin/hsm_console.rs        ← THE canonical binary (HTTP API + console router); must carry no required-features
│   ├── company_os/               ← the ledger/runtime monolith: 483 files, 446,048 lines
│   │   ├── http_*.rs             route handlers (tasks, companies, worker, ops, passport, …)
│   │   ├── *_governance.rs, daemon_auth.rs, runtime_daemons.rs, fleet_telemetry.rs, …
│   │   └── self_improvement/, http_tasks/governance_adoption_tests/, …
│   ├── tools/                    43k lines — tool registry, company_os_tools (64 `company_*` names), rtk_output, shell_tools
│   ├── harness/                  23k — sandboxing (posix_sandbox), harness runners
│   ├── llm/                      5k  — LlmClient, gateway scope
│   ├── eval/, council/, dream/, dks/, federation/, personal/, paperclip/, lcm/, rlm_v2/ …  research & optional subsystems
│   └── main.rs                   legacy TUI mega-binary (not product)
├── crates/                       31 workspace members
│   ├── hsm-agent-core            Turn / TurnExecutor (the one turn runtime)
│   ├── hsm-agent-runtime         RuntimeSession
│   ├── hsm-agent-{tools,transport,context,adapters,bindings,cli,web,provider-http}
│   ├── company-os-{api,core,command-runner,credentials,db-cli,pack-cli,run-capability,provider-*-cli}
│   ├── company-os-decision-engine   NEW, untracked (company_decision_solve)
│   ├── companyos-device             NEW, untracked (§3)
│   ├── hsm-extension-sdk / hsm-extension-wasi-runtime / hsm-session-mux / hsm-hashline / hsm-core / hsm-api-contract
│   └── external_integrations/hermes/hermes-bridge
├── migrations/                   430 sqlx migrations (Postgres is the world model)
├── web/company-console/          Next.js Company Console (81 pages); talks to hsm_console only
├── web_interface/                static marketing site
├── external/company-os-desktop/  Zeron fork — the ADR-0004 desktop (separate git tree)
├── native/company_os_native/     native worker bindings (napi)
├── native/companyos_desktop/     NEW, untracked SwiftUI app (§3) + 232 MB of untracked .build/
├── packaging/companyos/          NEW, untracked device installers/services (§3)
├── services/company-os-mcp-server/   npm MCP server + `connect` hosts
├── scripts/                      gates, wrappers, dist sync, market-readiness, mutation-auth inventory
├── config/                       authority matrix, passport packs, maturity gates, approval projections
├── docs/company-os/              product docs; CANONICAL_PRODUCT_PATH.md, PRODUCT_SPINE.json, supported-capabilities.json
├── docs/adr/                     0001–0004 (0004 = Zeron desktop is canonical)
└── skills/, .claude/skills/      agent skills
```

### 2.2 The rules that keep it maintainable (already in place — use them)

| Mechanism | What it enforces | Command |
|---|---|---|
| Product-spine ratchet (`PRODUCT_SPINE.json`) | Optional subsystems (paperclip, hypergraph, federation, eval, 31 legacy bins) may only *lose* spine references; `hsm_console` may reference none | `node scripts/product-spine-contract.mjs` |
| Canonical authority matrix (`config/company-os-canonical-authority-matrix.v1.json`) | Each surface is `authoritative`, `generated`, or `adapter`; release claims may not infer authority from a look-alike | read before claiming |
| Mutation-auth inventory | Every mutating route is principal-guarded, through central admission, or a classified exception; new lock-holding handlers must be in `HANDLER_OWNED_ADMISSION_ROUTES` | `scripts/company-os-mutation-auth-inventory.mjs` |
| Dependency boundaries + command registry | Typed wrappers carry the `company-os-command-runner` marker within a 24-line budget; every script is registered | market-readiness gate steps |
| Red squigglies | Post-edit drift guard | `bash scripts/agent-red-squigglies.sh` |
| Release inventory (`supported-capabilities.json`) | A capability is release-supported only after its evidence gate passes for a *clean* candidate | `scripts/company-os-market-readiness.sh` |
| Shared-tree doctor | Several sessions edit one checkout; attribute failures before touching foreign hunks | `node scripts/shared-tree-doctor.mjs --attribute` |

### 2.3 Maintenance hazards (numbers, not opinions)

| Hazard | Measure | Why it matters |
|---|---|---|
| Monolith module | `src/company_os/`: 483 files, 446k lines; **130 files > 1,000 lines, 21 files > 3,000**; `vcs_broker.rs` 9,972, `http_worker.rs` 9,198, `http_ops.rs` 8,511 | Root-crate test link needs ~24 GiB; the suite has not executed for days. Every review reads through 5–10k-line files. |
| Binary sprawl | 51 `[[bin]]` in the root `Cargo.toml`; 31 ungated legacy per the spine doc | Build tax (XProtect 143 ms/binary), release surface confusion |
| Two desktops + a third shell | `external/company-os-desktop/apps/zeron` (ADR 0004), `web/company-console-desktop` (Electron, non-canonical), now `native/companyos_desktop` (SwiftUI, untracked) | Both installers target `~/Applications/Company OS.app` |
| Two telemetry schemas | `hsm.telemetry.v1` (live collector) vs `companyos.telemetry.v1` (crate, no exporter) | Founder decision pending; join map itself asks for a translator |
| Two installers | `HSM-II/company-os-install/install.sh` (live) vs `packaging/companyos/install.sh` (`get.companyos.app`, does not resolve) | Two "one-command install" stories, one of them fictional |
| Dirty shared tree | 30 modified + 10 untracked paths; release gate refuses a dirty tree by design | No clean candidate can be frozen until sessions reconcile |

What a maintainability pass would be (not done here — it is a separate, decision-bearing task): split `http_worker.rs` / `http_ops.rs` / `vcs_broker.rs` by route family with the mutation-auth inventory as the safety net; gate or retire the 31 ungated bins; delete `web/company-console-desktop` per the spine doc; pick one telemetry schema; pick one desktop.

---

## 3. Device plane review — items 496–555

### 3.1 What actually exists (untracked, uncommitted, Codex session `rollout-2026-09-16T21-27-24`)

| Component | Size | Tests executed here |
|---|---|---|
| `crates/companyos-device/` — lib (policy, adapters, telemetry validator, paths, identity), `daemon_runtime` (file-IPC daemon), `service` (launchd/systemd/schtasks control), `doctor`, `harness_runtime` (spawn + pipe reader + signals), `main` (11 subcommands) | 2,323 Rust lines + 347 test lines; 4 deps (`serde`, `serde_json`, `serde_yaml`, `uuid`), **no HTTP client, no async** | 8 unit + 7 integration: **15/15 pass** (integration uses fake `claude`/`codex`/`npm`/desktop shell scripts) |
| `packaging/companyos/` — `install.sh` (115), `install.ps1` (36), uninstall ×2, Jamf/Intune wrappers (8/7/3), launchd plist, systemd unit, default `policy.yaml`, `Info.plist` | 244 lines | `node --test scripts/companyos-device-contract.test.mjs`: **4/4** (string-presence assertions only) |
| `native/companyos_desktop/` — SwiftUI app + `CompanyOSDesktopCore` client (spawns the `companyos` CLI) + keychain helpers | 477 lines + 21 test | `swift test`: **2/2** |
| `docs/companyos-device/` — ARCHITECTURE, JOIN MAP, ADMIN_POLICY, EMPLOYEE_INSTALL, SECURITY_AND_ROLLOUT, SLICES_1_4_DELIVERY, `control-plane.openapi.yaml` (3 paths) | 345 lines | — |
| `scripts/package-companyos-bundle.sh` | 40 lines | not run (requires `COMPANYOS_SIGNING_KEY`) |
| Server side (`src/`, `migrations/`) | **0 lines** — no `/v1/devices/*`, no `companyos.telemetry.v1`, no device table | — |

Live probe (this session, `COMPANYOS_SERVICE_MODE=direct`, scratch `COMPANYOS_HOME`):
- `daemon start` → healthy pid; `status` → live heartbeat; `adapters list` → 11 rows, 3 installed (`claude`, `codex`, `pi`).
- `harness launch claude-code --workspace … --version` → event stream `2.1.220 (Claude Code)`, `exited:0`. **Pipes work for one-shot commands.**
- `harness launch claude-code --workspace …` (interactive) → after 3 s `Warning: no stdin data received…`, then `Error: Input must be provided either through stdin or as a prompt argument when using --print`, **`exited:1` at t+6 s**. The daemon holds the child's stdin pipe open and never writes or closes it; there is no PTY.
- `status` reports `Device: … (unknown-host)` — `device_hostname()` reads only `COMPUTERNAME`/`HOSTNAME` env vars, which macOS does not export.

### 3.2 Item-by-item verdict

Legend — **Built+tested**: code exists and a test or probe exercised it in this session (fake harnesses noted). **Built, unverified**: code exists, not executed here. **Partial**: some of the item. **Contract only**: schema/OpenAPI/doc, no runtime. **Honest stub**: the CLI itself prints "unavailable in this build". **Absent**: nothing in the tree.

| # | Item | Verdict | Evidence |
|---|---|---|---|
| 496 | One-command install (`install.sh`/`install.ps1`) | **Built, not runnable** | Downloads from `https://get.companyos.app/releases` (curl → no response, domain does not resolve); dies unless `COMPANYOS_RELEASE_KEY_SHA256` is set; no bundle has ever been produced; `install.ps1` has **no online mode** ("pass -Bundle"). |
| 497 | Signed payload + checksum before execution | **Built, unverified** | Pinned key fingerprint → `openssl dgst -verify` → `sha256sum -c` (sh); Authenticode thumbprint (ps1). Never run end-to-end; contract test asserts the strings exist. Fail-closed by construction. |
| 498 | Idempotent installer | **Partial** | Re-run replaces binaries, keeps existing `policy.yaml`; `launchctl bootstrap` on an already-loaded agent fails and degrades to a "start manually" message. Untested. |
| 499 | `companyos enroll --org/--token` | **Honest stub** | Exits 1: "Managed enrollment is unavailable: this Company OS build has no enrollment-token exchange. No token was stored." Test `enrollment_fails_closed…` proves it. |
| 500 | Accountless local-first mode | **Built+tested** | Default policy `sync: local`, `telemetry: off`; every test runs with no server. |
| 501 | Auto-start via systemd/launchd/Windows service | **Partial** | launchd plist (`RunAtLoad`, `KeepAlive`) and systemd user unit (`NoNewPrivileges`, `PrivateTmp`) exist. Windows is a **Scheduled Task at logon**, not a service. Only `direct` mode was exercised; launchd path not run. |
| 502 | Uninstall preserving sessions; `--purge` | **Built, unverified** | `uninstall.sh` (11 lines) removes binaries/agent/.app, keeps `data` unless `--purge`. Not run. |
| 503 | Air-gapped bundle install | **Built, unverified** | `--bundle PATH` branch; same signing-key requirement. |
| 504 | Jamf/Intune/fleet packaging | **Built, guaranteed to fail** | Wrappers pass `--org/--token` → installer calls `companyos enroll` → exit 1 → `die "enrollment was not accepted"`. Every managed install aborts at its last step (F5). |
| 505 | `.deb`/`.rpm`, signed+notarized DMG, MSI/MSIX | **Absent** | Only a `.tar.gz` bundle; the macOS `.app` is assembled by the shell script from the tarball; no DMG, notarization, deb, rpm, or MSI anywhere. |
| 506 | `companyos://` protocol handler | **Built, unverified** | `Info.plist` registers scheme; Swift `onOpenURL` handles `companyos://connect?harness=…`. Needs an installed `.app` to test. |
| 507 | Tray "Managed by {Org}" | **Cosmetic** | `MenuBarExtra` exists; label = `COMPANYOS_ORG` env var, not enrollment/policy state. Always "Local mode" in practice. |
| 508 | `companyos` CLI | **Built+tested** | 11 subcommands; `open/status/doctor/daemon/harness/policy/adapters/telemetry/enroll/update`. |
| 509 | `companyos-daemon` | **Built+tested** | Refuses to run unless `--foreground`/`--once` (service-launched by design). |
| 510 | Live start/stop/restart/status | **Built+tested** | `employee_can_start_observe_restart_and_stop_the_live_daemon` (direct mode). |
| 511 | Shared-engine IPC for CLI and native UI | **Partial** | IPC = JSON files dropped in `data/ipc/{requests,responses}`, polled every 200 ms, "authenticated" by a token stored in the 0600 state file (a same-user boundary, not a socket; `daemon_socket_path()` is defined and unused). The native UI does **not** use IPC — it spawns the `companyos` CLI per call, including a 500 ms event poll (≈2 processes/s). |
| 512 | `status` against live health | **Built+tested** | Healthy iff `heartbeat_ms` < 2 s old; verified live. |
| 513 | `companyos doctor` | **Built+tested** | Paths, policy, update-channel, daemon, keychain binary, allowed harnesses. |
| 514 | `doctor --fix` real dependency repair | **Built+tested (fake npm)** | Creates dirs/policy/channel, starts daemon, `npm install -g` for claude-code/codex only. Real network install not exercised. |
| 515 | Self-update + rollback with org pinning | **Honest stub** | `companyos update` exits 2: "Self-update is not available in this build". `required_version_min` parsed, unused. No rollback. |
| 516 | Last-known-policy offline work | **Built (vacuous)** | Policy is a local file nothing ever refreshes; offline is the only mode. |
| 517 | Native first-run window | **Built, unverified** | SwiftUI window builds; it is a single view (health, workspace, two harness cards, provider key), not a first-run flow. Not launched here. |
| 518 | Native health chip (engine/policy/telemetry/update) | **Partial** | Four chips; "Policy" shows sync mode and "Update" shows the channel string — both hard-wired green, not health. |
| 519 | One-click repair | **Built** | Button → `doctor --fix`. |
| 520 | Connect-harness gallery | **Partial** | Two hard-coded cards (Claude Code, Codex). The 11-entry catalog is CLI-only. |
| 521 | Spaces + attention-sorted sessions | **Absent** | One workspace, one session, no list; sidebar "Sessions"/"Telemetry" labels are inert. |
| 522 | Live diff/commit sidebar | **Absent** | |
| 523 | Desktop pause/resume/stop | **Built (fake harness)** | Buttons → `SIGSTOP`/`SIGCONT`/`SIGTERM` on the process group via CLI. Windows: pause/resume "not yet implemented". |
| 524 | Multi-device steering, phone as peer | **Absent** | (Catalog itself says "Future".) |
| 525 | `HarnessAdapter` interface | **Partial** | A static `struct` catalog (`id, display_name, binary, install_command, attach_protocol`), not a trait; launch is hard-coded to `claude-code \| codex`. |
| 526 | Launch/attach/stream Claude Code | **Partial — one-shot only** | Verified: `--version` streams and exits 0; **interactive session exits 1 in ~4 s** (no PTY, stdin never written/closed). Only `-p`-style invocations can complete. |
| 527 | Launch/attach/stream Codex | **Partial — same runner** | Tested only with a fake `codex` script; the same pipe limit applies to the real TUI. |
| 528 | Adapter catalog: Cursor, Devin, Grok, Hermes, Pi, generic OpenAI, MCP, custom HTTP | **Contract only** | Entries exist; `harness launch` returns "catalogued but not executable in this release". Also lists `zeron` as an "External Zeron adapter" — a name collision with the ADR-0004 desktop. |
| 529 | Org allow-/deny-lists | **Built+tested** | Deny wins; unit tests + enforced in `launch`. |
| 530 | Local detection + install-or-instruct | **Built+tested** | PATH scan; npm install for two adapters; "missing; install: …" for the rest. |
| 531 | Event streaming without prompts/secrets in telemetry | **Vacuously true** | There is no telemetry exporter. Harness stdout/stderr go to local `events.jsonl` only. |
| 532 | OS keychain secret storage | **macOS only** | Swift `SecItemAdd` under `com.companyos.desktop`; Rust reads via `security find-generic-password` and injects `ANTHROPIC_API_KEY`/`OPENAI_API_KEY` into the child. Linux/Windows return `None`; doctor only checks that `secret-tool`/`cmdkey` exist. |
| 533 | Company-gateway-only model policy | **Contract only** | `require_company_gateway` and `allowed_model_providers` are parsed and validated, **never read** by any enforcement path (grep: only `lib.rs`). |
| 534 | Device identity + credential rotation | **Partial** | Identity: UUID + hostname in `device-identity.json` (0600), stable across non-purge reinstall — but hostname is `unknown-host` on macOS (F8). Rotation: absent on device; server has `mint_daemon_credential(rotate=true)`/`revoke` for native workers, no HTTP route, nothing on the device calls it. |
| 535 | Production enrollment against existing APIs | **Absent** | No route; join map says so. |
| 536 | Policy sync from governance ledger | **Absent** | Nothing fetches policy; `GET /v1/devices/{id}/policy` exists only in the OpenAPI file. |
| 537 | Signed remote update/restart/quarantine/revoke | **Absent** | No command queue, no signature verification, no client. |
| 538 | Device inventory in Console | **Absent** | `RuntimeDashboardPanel` lists native-worker daemons (`runtime_daemons`); no device registers there. `/workspace/fleet` shows anonymous opt-in installs — a different thing, and the join map correctly refuses to conflate them. |
| 539 | Version pin + % rollout APIs in Console | **Absent** | |
| 540 | Heartbeat: version, OS, policy hash, daemon state, harness IDs | **Local only** | `daemon-state.json` rewritten every 200 ms with `pid, started_at, version, policy_schema, heartbeat_ms, ipc_token`. No OS, no policy hash, no harness IDs, nothing transmitted. The `daemon_heartbeat` telemetry allow-list names those fields; nothing emits it. |
| 541 | Ledgered admin/device actions in Postgres | **Absent** | No server side. |
| 542 | Company isolation for devices | **Absent** | Device has no `company_id`; no server side. |
| 543 | Disk-backed telemetry queue, allow-listed | **Partial** | Allow-list validator exists and is unit-tested; **no queue, no exporter** ("this build ships no telemetry exporter or local queue" — the CLI's own text). |
| 544 | Desktop telemetry redaction pipeline | **Partial** | `validate_telemetry_event` *rejects* (does not redact) forbidden attribute names and unknown attributes; nothing calls it on a production path. |
| 545 | Levels off/minimal/standard/diagnostics | **Contract only** | Enum + "non-off needs a sink" validation; levels change nothing else. |
| 546 | In-app "What we send" + 24 h history | **Absent** | No view; `companyos telemetry explain` prints the static policy and vocabulary. |
| 547 | Device telemetry deletion / DSR | **Absent** | |
| 548 | Customer-managed telemetry sink | **Contract only** | `telemetry.sink` validated as present, never used. |
| 549 | Local mode, outbound off by default | **Built** | True by construction — the crate has no HTTP client (`lib.rs` header). Exception: `doctor --fix` runs `npm install -g`. |
| 550 | Desktop-exporter consent aligned with platform consent | **Absent** | No exporter; and the device uses a second schema (`companyos.telemetry.v1`) separate from the platform's `hsm.telemetry.v1` + `HSM_TELEMETRY=1` / `install.sh --telemetry` consent. |
| 551 | Fresh Linux/macOS/Windows install acceptance → healthy daemon | **Not performed** | No CI, no bundle, no key. Only in-process `direct`-mode tests on this Mac. Linux/Windows branches were never compiled or run here (delivery doc says the same). |
| 552 | Attach in ≤ 2 clicks | **Not met** | Choose workspace → Connect is two clicks; the session then exits with an error in ~4 s (526). |
| 553 | Allow-list blocks disallowed harnesses | **Built+tested** | |
| 554 | Console device visibility within one heartbeat | **Absent** | No heartbeat leaves the device. |
| 555 | Control-plane outage does not block local work | **Built (vacuous)** | There is no control-plane connection to lose. |

**Tally (60 items):** Built+tested 11 · Built, unverified or vacuous 12 (incl. 504, built but guaranteed to fail) · Partial 14 · Contract only 4 · Honest stub 2 · Absent 17 (incl. 551 "not performed", 552 "not met"). Items 535–539, 541–542 and 554 — the *governed* half of the vision — are absent on both sides of the wire; 540 exists only as a local state file.

### 3.3 Structural findings, most severe first

**F1 — Third product identity, colliding install path.** The scaffold names itself `companyos` / `com.companyos.daemon` / `com.companyos.desktop` / `get.companyos.app` / `Company OS.app`. ADR 0004 (founder, 2026-09-16) says the Zeron `company-os-desktop` "is the only customer shell"; the live install story is `HSM-II/company-os-install`. Both `packaging/companyos/install.sh:99` and `scripts/install-company-os-desktop-app.sh:22` write `~/Applications/Company OS.app` — whichever runs second silently replaces the other's app. The memory note from the split ruling already records this as a violation of "no second product name".

**F2 — Uncommitted doc edit overrides a founder ADR.** `git diff docs/company-os/CANONICAL_PRODUCT_PATH.md` shows the "Customer desktop → `external/company-os-desktop/apps/zeron/` (ADR 0004)" row **replaced** by "Employee device plane → `crates/companyos-device/`", and the "GPUiX abandoned (ADR 0004)" row **deleted**. This puts an unreleased, un-enrollable scaffold at the head of the "supported product spine" table and removes the canonical desktop from it. It should be reverted, or a new ADR must supersede 0004 — a doc edit cannot.

**F3 — Two telemetry schemas.** `hsm.telemetry.v1` (committed, live collector, Fleet page, install-time consent) vs `companyos.telemetry.v1` (crate constant, validator, no exporter). The join map itself proposes "a strict translator … or update the collector to accept both". Founder decision pending; until then the device plane has no telemetry at all, which at least keeps privacy trivially satisfied.

**F4 — Second installer with a fictional domain.** `get.companyos.app` does not resolve. The live server installer already answers 200. Two "one-command install" stories exist and one of them cannot be executed by anyone.

**F5 — Managed install is guaranteed to fail.** `install.sh --org X --token Y` ends by calling `companyos enroll`, which exits 1 by design, so the installer `die`s after having installed everything. The Jamf and Intune wrappers *require* org+token, so every MDM deployment aborts with "enrollment was not accepted". Either drop `--org/--token` from the installer until enrollment exists, or stop treating enroll's exit code as fatal.

**F6 — Pipes, not a PTY.** Seven catalog entries declare `attach_protocol: "pty"`; the runner uses `Stdio::piped()` for all three streams, never writes to or closes stdin, and never allocates a PTY. Result (verified): interactive Claude Code exits 1 in ~4 s; the native "Connect" button produces exactly this. The delivery doc admits "process pipes rather than a full PTY"; the catalog's "attach" and "two clicks" items do not.

**F7 — Validated-but-unenforced policy.** `allowed_model_providers`, `require_company_gateway`, `sync`, `data_residency`, `crash_reports`, `remote_diagnostics`, `update.required_version_min` are parsed with `deny_unknown_fields` and validated, then never read. An administrator who writes `require_company_gateway: true` gets a green "Policy is valid." and no enforcement — worse than the field not existing. Only `allowed/denied_harnesses`, `workspace.root_allowlist`, and `telemetry.level=off` have effect.

**F8 — Hostname bug.** `device_hostname()` reads `COMPUTERNAME`/`HOSTNAME` env only; macOS exports neither, so every Mac reports `unknown-host` (observed). `gethostname(2)` or `scutil --get LocalHostName` is the fix.

**F9 — Platform branches never run.** Windows "service" is `schtasks` at logon; pause/resume unimplemented on Windows; Linux `systemctl --user` path and Windows path never compiled or executed in this tree (macOS only).

**F10 — Wrong seams for the native UI.** The Swift app spawns the CLI per call (2 processes/s while polling events) and reads "Managed by" from an env var. The daemon already has a state file and an unused socket path; the UI should talk to the daemon, not the CLI.

**F11 — Untracked build artifacts.** `native/companyos_desktop/.build/` (232 MB, ModuleCache, `build.db`) sits untracked in the shared tree; `.gitignore` was edited to exclude it, which is correct, but it is still a 232 MB payload on a disk that has 16 GiB free against a 24 GiB test-link floor.

What is *good* about the scaffold, so the review is fair: it is small, dependency-light (4 crates, no async, no HTTP), fail-closed everywhere it cannot deliver (enroll, update, signing key, unknown adapters, non-UUID session ids), honest in its own `--help`/`explain` text, and the join map is a genuinely correct analysis of which existing platform authorities (`runtime_daemons`, `daemon_auth`, `governance_events`, `fleet_installs`) a device plane should reuse rather than duplicate. The problem is the catalog's framing and the naming, not the code quality.

### 3.4 The two bars

| Bar | Holds? | Evidence |
|---|---|---|
| 1. Console → ledger → native worker loop remains live | **Unchanged — live in code and data, not released** | The device crate adds zero server code, so it neither helps nor harms this loop. Independently: `releaseGate: "blocked"`, 6/20 gate yesterday, 3 code regressions from uncommitted trace work, Rust tests unexecuted, tree dirty. The `CANONICAL_PRODUCT_PATH.md` edit (F2) *does* harm the loop's documentation by removing the canonical desktop from the spine. |
| 2. Employee can **install**, **enroll**, **attach a permitted harness**, **work locally/offline**, and be **governed through the same ledger** | **1 of 5 legs** | Install: no release, no key, no domain. Enroll: stub. Attach: one-shot only, interactive exits. Local/offline: yes (the only mode). Governed through the ledger: no — nothing crosses the wire in either direction. |

The corrected catalog's own framing is right: 496–555 are a **plan with a Phase-0 scaffold behind it**, not shipped functionality. Even "Phase 0" per `SECURITY_AND_ROLLOUT.md` ("signed bundles, idempotent install/uninstall, user services, status, doctor, offline policy on all three OS families") is not met: no signed bundle exists and two of three OS families have never run.

---

## 4. What I ran and did not run

**Ran (all pass):** `cargo test -p companyos-device` 15/15 (2.41 s integration, fake harness scripts) · `swift test --package-path native/companyos_desktop` 2/2 · `node --test scripts/companyos-device-contract.test.mjs` 4/4 · live daemon + real `claude` 2.1.220 (`--version` ok; interactive exit 1) · `curl` to both install URLs (200 / no response).

**Not run:** root-crate Rust tests (24 GiB link floor, 16 GiB free) · Console tests/lint/tsc · market-readiness gate (yesterday's run cited) · `package-companyos-bundle.sh` (needs a signing key) · any Linux/Windows path · the SwiftUI app itself (built, not launched) · ghcr image visibility · real `codex` interactive probe (same runner; not needed to establish F6) · `claude -p` through the daemon (would spend real model calls).

## 5. Next actions

Executable now, no product decision needed:
1. Revert the `CANONICAL_PRODUCT_PATH.md` hunk that removes the ADR-0004 rows (`git checkout -p docs/company-os/CANONICAL_PRODUCT_PATH.md`), keeping the unrelated hunks — or park the device row under "Legacy / research" as *Phase-0 scaffold, untracked*.
2. Make `install.sh` not die on enroll (or drop `--org/--token` and the MDM wrappers) until an enrollment route exists (F5).
3. Fix `device_hostname()` (F8); remove the 7 unenforced policy fields or enforce them (F7); mark `attach_protocol` honestly (`pipe`) until a PTY exists (F6).
4. `rm -rf native/companyos_desktop/.build` (232 MB, already gitignored).

Founder decisions (blocking anything else):
5. **One product identity** — ADR 0004 says Zeron; either the SwiftUI app and `com.companyos.*` are renamed into the `company-os-desktop` / `com.hsmii.companyos.desktop` family and the crate becomes its daemon, or a new ADR supersedes 0004. Not both shells.
6. **One telemetry schema** (`hsm.telemetry.v1` is live; the crate's validator can be re-pointed at it in an afternoon).
7. **One installer** — the device installer should install the desktop binary + daemon only and defer the server stack to `HSM-II/company-os-install`, as the split ruling already says.
8. Whether the device plane is in scope for the private-alpha subject (ADR 0002 says the attended Console is). If not, it stays out of `supported-capabilities.json` and out of the spine table until enrollment + heartbeat + one console row exist end-to-end.
