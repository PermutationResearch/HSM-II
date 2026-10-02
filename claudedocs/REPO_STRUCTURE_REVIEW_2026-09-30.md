# Repository structure review: HSM-II / Company OS (2026-09-30)

**Target:** `main` at `9bbde2c6`.

**Method:**
- Seven read-only evidence sweeps: persistence, auth, routes, harness/tools, interface layers, organization, and tests.
- The reviewer then re-verified every P0 and every load-bearing P1 against `git show HEAD:<path>`.
- The two CI gates were re-run on a clean `git archive HEAD` export in scratch space.
- Nothing was built. No cargo, npm test, or DB query was run. Disk had 1.6–1.9 GiB free, and `cargo-reliable.sh` refuses tests below 24 GiB.
- `git status` was identical before and after the sweeps: no sweep wrote to the tree.

**Claim status:**
- **[verified]** means the reviewer re-read the cited HEAD lines in this session, or re-ran the check.
- Unmarked claims come from a sweep citation and were not independently re-read.
- **UNVERIFIED** marks an inference nobody confirmed.

**Companions, cited and not repeated:**
- `claudedocs/HARNESS_SYSTEMS_REVIEW_2026-09-29.md`, cited as H-§.
- `claudedocs/COMPANY_OS_SYSTEMS_REVIEW_2026-09-29.md`, cited as S-§.
- Where those findings changed on main since 09-29, this document says so.

The Harness Playbook text is not in this repository. The principles below come from the review brief.

---

## A. System one-liner

A rigorous Postgres control plane (Company OS: SQL-narrowed delegations, append-only journals, admission ratchets) sits inside a 900K-line Rust monolith. The monolith still compiles an older research system, and it is fronted by a Next.js server that is a second agent runtime, a second approval client, and a shared-bearer proxy. The gates that would keep the two honest are red on `main` or not run by CI at all.

### Design envelope

- **What it is.** It is a host/control plane (`hsm_console` + Postgres) with a harness inside it (AgentChat via `hsm-agent-transport`/`-runtime`) and a console (`web/company-console`) that has grown into a BFF, a runtime and a provisioner. It also still carries a pile of scripts and legacy binaries: 55 `src/bin/*` files, 18 CI workflows and 520 scripts.
- **Who it fits.** The tree works for "one operator, localhost, trusted Next server." The Rust core is built for more; the edges are not.

| Stress case | Supported? | Deciding evidence |
|---|---|---|
| Multiplexed workspace | **Partial** | For: tenant transactions, RLS, per-company delegations. Against: one host-wide transport bearer lists **all tenants** (`http_companies.rs:643-668` [verified]); MCP `env_refs` resolve against one process env shared by every company (`mcp_registry.rs:633` [verified]). |
| Remote driver (CLI/device) | **No** | The CLI path is a Console proxy that lends the host bearer to any token-shaped string (C1). CLI grants are composed client-side from generic routes (C10). The narrow Rust host transaction is on the unmerged `fix/cli-human-grants`. |
| Spectator / audit | **Partial** | For: per-aggregate append-only journals plus `governance_events`. Against: journals are derived by triggers from mutable rows, there is no company-wide order, replay/rebuild/export has zero production callers (C11), and the receipt ratchet is red (C2). |
| Factorio (autonomous / hostile input) | **No** | Any `company_os:tools` holder can decide tool-call approvals (C4). An overlay-note bypass skips the prompt fence (C5). The MCP credential gate is a denylist (C6). The kill switch is admission-only (S-§0, unchanged). |

---

## B. Tree map

| Path | Role | Owns truth? | Trust boundary | Risk / notes |
|---|---|---|---|---|
| `migrations/` (457 SQL, 104K lines) | Schema, SQL authority functions, triggers | **Yes**: the real contract | host DB | Forward-only, provenance-guarded (`database.rs:108-148`). But 46 versions are future-dated, 9 were edited after add, and dispatcher functions are redefined 17–24×, sometimes by `pg_get_functiondef` text surgery (C16). |
| `src/company_os/` (526 files, 484K lines) | Company OS host: HTTP, admission, workers, harness wiring | Yes (writes) | host | God files: `http_worker.rs` 9.2K, `http_ops.rs` 8.9K, `work_package_api.rs` 7.8K lines. 0 compile-checked queries (C13). |
| `src/bin/hsm_console.rs` | Product binary (`default-run`) | — | host | No-auth env escape needs **both** vars, and only applies when no bearer is set (`:150-172` [verified]). |
| `src/` (other ~100 modules) | HSM-II research system: council, dks, dream, federation, mirofish, personal, … | Partial (own SQLite/RooDB/JSON stores) | host | About 37K lines unreachable from `hsm_console`, compiled every build (C15). `personal` (13.5K) is coupled into `http_worker`/`http_ops`. |
| `src/main.rs` (15K lines), `hypergraphd`, `hsm-api`, `conductord`, `teamd`, `hsm_a2a_adapter`, `personal_agent` | Legacy HTTP servers | Yes (file stores) | host, **no/weak auth** | Outside every route inventory (C14). |
| `src/api/mod.rs` | Legacy API router with file-backed approvals | Yes (`approvals.json`) | host | Mounted only by `hsm-api` and `personal_agent` [verified]. The Console still calls it (C10). |
| `src/harness/` (67 files) | Grab-bag: file ApprovalService, sandbox, docker_bash, ledger | Partial | host | The second approval store lives here. |
| `src/tools/` (60) | ToolRegistry (10K-line `registry.rs`) | — | host | One of 5 tool registries (C15). |
| `crates/hsm-agent-{core,runtime,transport,tools,context}` | Agent turn loop and tool executor | No | host | Clean layering, no cycles. `session_kernel/` is dead in prod (H-§, still true). |
| `crates/hsm-agent-{adapters,bindings,web}`, `hsm-compaction-window-bench` | Unused crates | No | — | Zero consumers. |
| `crates/company-os-core` | DB bootstrap, migrations, guardrail contract, command ledger | Partial | host | 49 sqlx tests, **not run in CI** (C3). |
| `crates/hsm-api-contract` | Rust domain types | No | — | Not a wire contract. TS never consumes it. |
| `crates/companyos-device`, `-ida-broker`, `-credentials` | Device daemon, identity broker | Partial | device | Dirty in the working tree. Not deeply reviewed. |
| `web/company-console/` (855 files, 123K lines of app) | Console + BFF + **second agent runtime** | **Yes (should be no)**: run-loop state, CLI grant state, on-disk tenant bindings | client/server-held secrets | C1, C10. 47 API route handlers, no `middleware.ts`. |
| `web/app`, `web/components`, `web/lib`, `web/package.json` | Second Next app ("hsm-ii-dashboard") | No | — | Legacy. `gen-ui/stream` is an unauthenticated model-spend POST. Delete it. |
| `web/company-console-desktop` | Electron shell (superseded) | No | — | Still built in CI. |
| `web_interface/` | Static marketing site | No | public | Clean. |
| `services/company-os-mcp-server` (15K TS) | MCP bridge to host | No | client | Uses the shared bearer. Its `strict` mode takes model-supplied `confirm`/`actor`. |
| `services/*` (others) | Attune, desktop MCP, gateway transports, credential gateway, host recovery, executor, harnesses | No | mixed | None touches the DB directly, which is good. The credential gateway binds `0.0.0.0` (UNVERIFIED network). |
| `company-os-sdk/` (submodule) | OpenAPI + clients | No | — | The Console does not use it. The pointer is dirty (checkout ≠ pinned). |
| `external/` (gitignored, 1.4 GB) | Desktop app (Zeron), vendored repos | — | — | Tracked scripts and `CANONICAL_PRODUCT_PATH.md` depend on it, but a clean clone lacks it. |
| `third_party/nanocodex`, `external_integrations/` | Vendored references | No | — | Provenance documented. |
| `tests/` (102 files, 189 sqlx tests) | Strongest invariant proofs | — | — | **43 of 46 sqlx files are never run by CI** (C3). |
| `test_suite/`, `tests/test_*.py` (13) | Orphan tests | — | — | No runner. Delete. |
| `scripts/` (520) | Gates, launchers, smoke tests, ops | — | host | About 12 gates not wired to CI. `pgvector-sweep.sh` can drop an arbitrary DB (C19). |
| `.github/workflows/` (18) | CI | — | — | Strong where wired (`cargo test --lib` on PG, mutation-auth check). Its gaps are C3. |
| `config/` (70) | Classifications, baselines, authority matrices | Partial (gate baselines) | — | `runtime-grant-classifications.json:199` describes `ledger_checkpoints` behaviour that has no caller. |
| `docs/` (471), `documentation/`, `docs-site/`, `claudedocs/` (399), `plans/`, `knowledge_base/`, `life/`, `memory/` | 8 doc roots | No | — | Docs that lie: see §11. |
| `.claude/` (577 tracked incl. `hermes-main` 377 and `hermes-optional` 129 vendored skills), `.agents`, `.codex`, `.windsurf`, `.recursive/run` (156 run logs), `.mimocode`, `.memoire`, `.cass` | Agent tool config/residue | No | — | Freeze or gitignore everything except `.claude`, `.agents`, `.codex`. |
| `.beads/`, `tasks/` (`todo.md` 2.9 MB) | Work ledger | Yes (work tracking) | — | Large committed data. |
| Root binaries: `CompanyConsoleAd.mp4`, a 5 MB GLB byte-duplicate of a file under `web/remotion…`, PNGs; **untracked and not ignored**: two `*.PNG`, `demo-logo-3d (1).glb`, `:memory:.ses`, `Library/` | Residue | No | — | One `git add -A` away from being committed. |
| Secrets on disk: `.env`, `company-os-api.bearer`, `certs/*.key` | — | — | — | Ignored today. **The bearer blob is in local git history** (C8). |

---

## C. Critical findings (by severity)

### P0

**C1. `/api/cli-proxy/**` hands the host transport bearer to anyone who presents any 32-character string.** [verified]
- **Where:**
  - `web/company-console/app/lib/cli-proxy-server.ts:7-20` checks only the *shape* of the caller's `Authorization: Bearer [A-Za-z0-9_-]{32,512}`. It then sets `authorization: Bearer $HSM_COMPANY_API_BEARER_TOKEN` and forwards the caller's string as `x-hsm-principal-token` to any `/api/company/**` path, for any method.
  - `app/api/cli-proxy/[[...path]]/route.ts` exports it for GET/POST/PATCH/PUT/DELETE with no `verifyOperatorToken`.
  - No `middleware.ts` exists [verified].
- **Failure mode:** every Rust route guarded only by the transport bearer becomes reachable by anyone who can reach the Console port. Examples:
  - `GET /api/company/companies` (`http_companies.rs:643-668` [verified]) returns **every tenant's** `context_markdown` and `webhook_url`. It reads from the raw pool, not a tenant transaction.
  - The bootstrap/specialized mutations excluded from admission (`http_ops.rs:560-600`, sweep) include `POST /api/company/companies`, which returns a fresh owner token.
- **Exposure:** `npm start` is `next start -p 3050` without `-H` [verified]. Next's default is all interfaces; not probed.
- **The test enshrines the hole:** `scripts/cli-auth-routes.test.mjs:80-100` sends `"a".repeat(48)` and asserts it is forwarded. That test is also not in any npm script (C3).
- **Minimal fix:**
  - Resolve the presented token against the host (`POST /api/company/cli-auth/session`) before forwarding, and deny-list the broker-only paths.
  - Structurally, the host should accept CLI principal tokens *without* the transport bearer on a narrow `/api/company/cli/*` family, so the Console never lends host authority.

**C2. `main` is red on two of its own CI-enforced gates, from committed code.** [verified by re-running on a clean HEAD export]
- **Mutation-auth inventory:** `node scripts/company-os-mutation-auth-inventory.mjs --check` exits 1.
  - `POST …/memory/source-watches/:watch_id/{refresh,disable}` (`src/company_os/memory_source_watch.rs`, commit b45bec11) take the authority lock in-handler (`authorize_mutation_tx`).
  - Neither route is registered as handler-owned, so the central guard is also held across the handler: "lock lifetime regressed … above the recorded baseline of 0". The checker calls this a deadlock; that was not observed at runtime.
- **Receipt coverage:** `node scripts/company-os-mutation-receipt-coverage.mjs --check` exits 1.
  - 24 handler-owned routes are missing a receipt against a baseline of 0, and the universe is 276 against a baseline of 245.
  - Affected files: agent_channel (6), enterprise_context (6), improvement_episodes (4), decision_* (6), review_artifacts (1), workflow_frame_operations (1).
  - At least `agent_channel` ack does write a receipt (`agent_channel.rs:1746-1760`), so some of these are scanner misses on a module-local `receipt()` wrapper. The ratchet can therefore no longer tell a regression from a naming collision.
- **Structural meaning:** both gates live in `company-os.yml`, which is path-filtered. Code reached `main` through an `integrate/*` branch without the gate being green. A gate that does not block merges is documentation.

### P1

**C3. The strongest security proofs are not run by CI.** [verified]
- **Rust.** `.github/workflows` runs:
  - `cargo test --lib` (on Postgres, about 1,457 in-lib `#[sqlx::test]`);
  - `cargo test --locked -p hsm-agent-{core,runtime,transport,provider-http,cli}` and `-p hsm-agent-tools`;
  - exactly three integration targets: `--test company_os_routes`, `--test webauthn_human_approval` and the sacred-loops script.
- **Never run (Rust):**
  - The other 43 sqlx-bearing `tests/*.rs` files, including `append_only_event_ledgers`, `company_agents_privileged_role_guard`, `authority_scope_enforcement`, `ag3_token_keyed_authority`, `authority_caller_binding` and `replay_export_tenant_boundary`.
  - `crates/company-os-core` tests, including `command_ledger.rs:671` separate-approver.
- **Console.** 52 of 126 `scripts/*.test.mjs` are in **no** `package.json` script. That includes `cli-auth-broker`, `cli-auth-routes`, `company-scoped-route-contract`, `email-draft-approval-contract`, `provider-credential-boundary` and `receipt-only-routing`.
- **Failure mode:** a regression in append-only triggers, privileged-role guards or tenant boundaries merges green.
- **Fix:**
  - Add one CI job: `cargo test --locked --tests` plus `-p company-os-core -p company-os-api` against the existing pgvector service.
  - Add a coverage contract: every `tests/*.rs` and every `scripts/*.test.mjs` is either wired to a job or listed with a reason.

**C4. Tool-call approvals do not require a human, and deciding needs the same scope as executing.** [verified]
- **Where:**
  - `tool_call_approvals.rs:57` sets `requested_by = "run:<uuid>"`.
  - The grant query only requires `decided_by<>$requester` (`:143-155`).
  - The INSERT writes `policy_reason 'tool policy requires human approval'` but no `required_authority` (`:225-247`).
  - `agent_oversight.rs:232-234` then returns `Ok(())` for any actor.
  - Per the auth and harness sweeps, the decide route needs only `company_os:tools`.
- **Failure mode:**
  - Any `company_os:tools` principal can approve any pending tool call: a CLI worker, another agent binding, or a human AgentChat member.
  - "Separation of duties" is a string that can never equal a principal name.
  - Whether a model-backed agent can reach the route through a tool is UNVERIFIED; no agent tool calls it.
- **Fix:**
  - Add a distinct `company_os:approvals` scope.
  - Stamp `required_authority='human'|'owner'` at insert for high-risk domains.
  - Store `requester_principal_kind/id` and enforce decider ≠ requester, and decider `adapter_type IS NULL`, in SQL.

**C5. The task-note prompt fence has a bypass.** [verified]
- **Where:**
  - `agents.rs:2218-2226` classifies a note as a harness overlay if `actor=="harness_overlay"` **or** `meta.kind=="harness_overlay"`.
  - `:2480-2512` renders the last 8 overlays **unfenced**, under the heading "Task-local harness overlay".
  - `POST …/stigmergic-note` (`http_tasks.rs:~841-916`) stores caller `meta` verbatim, after redaction only.
- **Failure mode:** any note writer can land instruction text outside the 0c0da6bd fence.
- **Fix:** reject reserved `meta.kind`/`actor` values on the note route, so only the `/harness-overlay` route can write them. Or fence overlays as well.

**C6. The MCP credential gate is a denylist over one host environment shared by all tenants.** [verified]
- **Where:** `mcp_registry.rs:633` does `std::env::var(reference)` for any name not on the reserved prefixes/names (`:760-800`).
- **Failure mode:**
  - A company-registered stdio server can pull `GITHUB_TOKEN`, `STRIPE_*`, `COMPANYOS_*` or `SSH_AUTH_SOCK`.
  - Company A can name company B's variable.
  - The test at `:2994` asserts `GITHUB_TOKEN` is allowed.
  - The stdio `command` is any host binary, with no sandbox (sweep).
- **Fix:** an allowlist namespace (`COMPANY_<id>_MCP_*`) or a per-company secret store, plus a test that `HOME`, `PATH` and a random `FOO_SECRET` are refused.

**C7. Human authority is guarded in Rust only. Agent authority is guarded in SQL.**
- **Where:**
  - `20260831030000__human_company_membership_device_authorization.sql:334-341` grants `hsm_company_runtime` direct `INSERT,UPDATE` on `company_human_memberships`, `company_device_authorizations`, `human_devices`, `human_identities` and `company_membership_invitations` [verified].
  - By contrast, `company_delegations`, `company_principal_tokens` and privileged `company_agents.role` go through SECURITY DEFINER functions or guard triggers.
  - The owner/admin approval check exists only in `human_access/mod.rs` (sweep).
- **No revocation path:** there is no route that revokes a membership, device authorization or device on main (sweep).
- **Failure mode:** any runtime-role SQL writer can mint an owner membership. A lost device stays authorized.
- **Fix:** DEFINER functions (`company_human_membership_admit`, `…_device_authorize`, `…_revoke`), revoke the direct grants, and add a guard trigger in the `company_agents_guard_privileged_role` pattern.

**C8. The live transport bearer is in local git history.** [verified by blob hash only; the value was not printed]
- **Where:** `git hash-object company-os-api.bearer` equals the blob committed in `75fef3884` and `78329726a`. These are reachable from `refs/heads/wip/working-tree-snapshot-20260731` and `refs/wip/airflow-checkpoint-20260801-012644`. No remote branch contains them.
- **Why it matters:** combined with C1 and C9, this bearer is a cross-tenant read credential plus bootstrap/recovery authority.
- **Fix:** rotate the bearer, then delete or rewrite both refs.

**C9. The transport bearer is a latent owner credential for dormant tenants.** (sweep; not re-read)
- **Where:** `work_package_api.rs:2302-2340, 2584` mints a 30-day owner token when no active token exists. The route is excluded from admission (`http_ops.rs:566`), and the test `:5679` enshrines this.
- **Fix:** owner recovery requires an out-of-band ceremony (DB-owner CLI or a human device owner), never the shared bearer.

**C10. The Console is a second authority, not a projection.**
- **Approval interaction is wired to the legacy server.** [verified]
  - `app/api/agent-runs/interaction/route.ts:113-127` POSTs `/api/approvals/decide` with `actor:"operator_interaction"` to `HSM_CONSOLE_URL` (`:3847`).
  - That route exists only in `src/api/mod.rs:583`, which is mounted by `hsm-api`/`personal_agent`, not `hsm_console`. Its backing store is the file store `harness::ApprovalService` (`src/harness/approval.rs:44-80`).
  - Against the product host this path can only 404, surfaced as 502. Against a legacy host it decides against a *different* approval store with an asserted actor.
  - Then, at `:166-190`, it PATCHes the run's whole `meta` blob with a TS-computed `loop_state`.
- **The run-loop state machine is TS-only.** `runtime-contract.ts:156-175` defines `ALLOWED_LOOP_TRANSITIONS`. The browser gates on it, then writes `agent_runs.meta` via generic PATCH. No Rust transition table was found (sweep grep, UNVERIFIED exhaustive).
- **CLI grants are composed client-side.** `app/lib/cli-auth-provision.ts:41-112` makes 8+ generic calls:
  - create agent;
  - one delegation per scope;
  - 1 h and 90 d principal tokens.
  - It has no transaction, no compensation and no idempotency.
  - Its state lives in `globalThis` Maps (`cli-auth-broker.ts:39-42`).
  - The access/refresh split is cosmetic, because both are ordinary principal tokens (`cli_auth.rs:180-205`).
  - CLI identity is `role='worker' AND name LIKE 'companyos-cli-%'` (`cli_auth.rs:57-66`), a naming convention used as authority.
- **A second agent runtime.** The Next server owns:
  - the provider call (`agent-chat-provider.mjs`);
  - the content-safety policy (`chat-safety-policy.ts`);
  - work-mode budgets;
  - turn routing in `agent-chat-server.ts` (5.0K lines) and `agent-chat-stream-server.ts` (3.1K lines);
  - direct executor/harness calls with `HSM_EXECUTOR_CONTROL_TOKEN`;
  - a JSONL turn log on disk.
  - `canonical-worker-dispatch.ts` itself says the direct-harness path would be "a second inferred completion lifecycle". That path is still callable.
- **`yc-bench/run` spawns local processes with no operator auth.** [verified] Its only gate is client-controlled Host/Origin headers plus a constant header value (`route.ts:50-80`).
- **Minimal fix:**
  1. Delete the `/api/approvals/decide` call and use the principal-derived tool-call-approvals route.
  2. Move `RunLoopState` and its transitions into Rust, with dedicated verbs instead of `meta` PATCH.
  3. Land the one-transaction CLI grant route and delete `cli-auth-provision.ts` in the same PR (already decided; see the cli-grants memo).
  4. Add a deny-by-default `middleware.ts` with an explicit public list.

### P2

**C11. The projection is the authority, and the journal is its shadow.**
- **Where:**
  - About 30 mutable aggregates emit their events via `BEFORE/AFTER UPDATE` triggers. Example: `20260809100000__task_state_event_sourcing_foundation.sql:128-201`, where `task_state.rs:278-286` sets a GUC then runs a raw `UPDATE tasks SET state`.
  - `company_rebuild_projection`, `company_record_replay_checkpoint` and `company_export_event_stream_head` have **zero** callers in src/crates/scripts/web/services [verified]. Only tests and docs use them.
  - `ledger_checkpoints.rs` has no callers (S-§, still true), yet `config/company-os-runtime-grant-classifications.json:199` says it "reads and appends signed checkpoints".
  - There is no company-wide order: a task spans at least 6 streams, and `governance_events` orders by `created_at`.
- **Fix:**
  - For tasks, runs and approvals, invert the direction: the event INSERT is the write, and the row is maintained from it.
  - Add a per-company `bigserial` on `governance_events`.
  - Schedule `company_rebuild_projection` plus drift checks so the machinery runs in production.

**C12. Dual writers on core state.**
- **Where:**
  - `tasks.state` has a ratchet at `HIGH_WATER_MARK=47` raw writers outside `task_state.rs` (`scripts/check-task-state-authority.sh:20` [verified]), although the module claims to be the "single authority".
  - `agent_runs.status` is written by 7 files.
  - `company_approval_requests` is a mutable row with no event stream and 4–9 writer files.
  - Budgets have 4 live representations, plus a dead `budgets` table.
- **Fix:**
  - Route every write through the authority module.
  - Drive the ratchet to 0 and make it a hard fail.
  - Add a DB trigger that enforces the transition table, not just the vocabulary CHECK.

**C13. The schema is implied by 8,000 string queries.**
- **Where:** 0 uses of `sqlx::query!`/`query_as!` in src or crates [verified], and no `.sqlx/` directory. About 8K `query(`/`query_scalar(`/`query_as::<` call sites.
- **Failure mode:** column drift from the 97 event-sourcing migrations (08-09 → 08-11) is caught only by the tests that CI actually runs (C3).
- **Fix:** start with `sqlx prepare` for `src/company_os/{task_state,agent_runs,tool_call_approvals,work_package_api,human_access}` behind an offline `.sqlx/` check.

**C14. Six more HTTP servers live outside every auth, admission and receipt inventory.**
- **Coverage:** the inventory's `sourceRoots` are `src/company_os` and `src/console` only.
- **Unmanaged servers:**
  - `hsm-api`: `src/api/mod.rs`, static bearer with an `HSM_API_REQUIRE_AUTH=0` off switch, `/api/approvals/decide`.
  - `hyper-stigmergy`: `src/main.rs`, about 46 routes, no auth layer; the comment at `:11018` says so.
  - `hypergraphd`: no auth.
  - `conductord`, `hsm_a2a_adapter` and the federation server: no auth. The federation server uses `{id}` path syntax under axum 0.7, so its routes probably never match (UNVERIFIED).
  - `web/app`: legacy Next, unauthenticated `gen-ui/stream` model spend.
- **Mitigation:** all bind 127.0.0.1 by default.
- **Fix:** retire them behind `legacy-binaries` (most already are), delete `web/app`, and either add `src/api` to the inventory or delete it once C10's caller is gone.

**C15. Dead weight compiled into the product, and duplicated concepts.**
- **Features gate routes, not code.** `default=["full"]`, and family features are empty lists. PLUGIN_RING.md admits modules still compile.
- **Unreachable modules:** about 37K lines are not reachable from `hsm_console`, including `mirofish`, `dream`, `dks`, `autonomous_team`, `batch_runner`, `navigation`, `communication`, `council` and `federation`. `src/main.rs` alone is 15K lines.
- **Four undeclared bins** are auto-discovered: `hsm_acp`, `hsm_dream_snapshot_dedupe`, `hsm_memory_embed_backfill` and `hsm_workspace_clone_bench`.
- **Duplicates:**
  - **5 tool registries:** `ToolRegistry`, `hsm_agent_tools::Tools`, `coder_assistant/tools.rs`, `pi_tools.rs` and `agent_core::ToolHandler`, plus a sixth catalog in the TS MCP server.
  - **4+ provider abstractions:** `HttpChatService`, `LlmClient`, `pi_ai_compat` and `hsm-agent-provider-http`. The last is unused by prod.
  - **4 approval stores:** DB `company_approval_requests`, file `approvals.json`, `workflow_frames` and `run_capability_actions`.
  - **2 prod worker loops:** `ProviderTurnExecutor` and the hand-rolled `EnhancedPersonalAgent` loop at `personal/enhanced_agent.rs:2782`.
  - **3 fence dialects.**
- **Dead code:** `session_kernel` (H-§, still dead), `RegistryToolFacade` (a public policy-bypass footgun with no callers), and `hsm-agent-{adapters,bindings,web}`.

**C16. Migration-authoring habits.**
- **Future-dated versions:** 46 migrations carry versions later than their add date, including `20261001*` merged on 09-30. A real 10-01 migration can therefore sort before them.
- **Edited after add:** 9 files, including `20260917020000__fleet_telemetry` (+7 days) and `20260904080000__company_lifecycle` (+11 days). This is a checksum hazard for any DB that applied the old bytes (see memory: 20260823032000 drift).
- **Redefined functions:** shared dispatchers are re-created per family (`company_rebuild_projection` 24×, schema-registry CHECK dropped and re-added 23×). Seven migrations splice function bodies via `pg_get_functiondef`. The live body is reproducible only by replaying about 97 migrations in order.
- **Fix:**
  - Table-driven dispatch (`aggregate_kind → function` rows).
  - A CI test that diffs `pg_proc` on a fresh DB against a committed manifest.
  - Stamp versions at merge time.

**C17. The error model leaks storage internals.** 34 per-file `type ApiError = (StatusCode, Json<Value>)` aliases; only about 6.5% of error bodies carry a `code`. At least 10 files define their own `db_err(e) → e.to_string()`, which returns SQL and constraint text to clients. `list_companies` does the same [verified].

### P3

**C18. Repository hygiene.**
- **Worktrees and branches:** 38 worktrees, 107 local branches, 83 merged. `fix/src-review-remaining` holds **167 unmerged commits** that exist only in an ignored `.claude/worktrees/` directory.
- **Untracked, not-ignored binaries at root:** see §B.
- **Docs:** 8 doc roots and 11 agent-config directories.
- **Lockfiles:** 18 tracked. Root `package-lock.json` is an empty stub.
- **Committed report artifacts:** `tasks/todo.md` 2.9 MB, `claudedocs/src-line-review/findings.json` 1.6 MB, `docs/repository-audits/*.csv` 2 MB.

**C19. Ops footguns.**
- `scripts/pgvector-sweep.sh:18,27,130` runs `DROP DATABASE IF EXISTS $SWEEP_DB` on the admin URL derived from the live DB URL, with no guard that `$SWEEP_DB` ≠ the source DB [verified].
- The no-auth env escape ships in the product binary (C-row `hsm_console`). It requires two explicit env vars and no bearer. It is low risk, but it should be `cfg(test)`/feature-gated, because `daemon_auth.rs:27` promises "no environment escape hatch".
- `HSM_WORK_PACKAGE_ENFORCE_DELEGATION` can turn delegation enforcement off host-wide for companies without metadata (sweep).

---

## D. Dual authorities and legacy paths

| Concept | Competing writers / readers | Which should win |
|---|---|---|
| Approvals | DB `company_approval_requests` (tool calls, outbound, command ledger), file `approvals.json` via `src/api` + `harness::ApprovalService`, `workflow_frames.rs:683`, `run_capability_actions.rs:560`, mailops SQLite (S-§), Console `interaction/route.ts` → legacy `/api/approvals/decide` | DB, through one decide transaction with principal-derived actor |
| Run loop state | Rust `agent_runs.status` (7 writer files) **and** TS `ALLOWED_LOOP_TRANSITIONS` writing `meta.loop_state` via PATCH | Rust enum + verbs |
| Task state | `task_state.rs` plus 47 raw writers (ratchet) | `task_state.rs` |
| CLI credentials | Console `cli-auth-provision.ts` (client-composed, 8+ calls), `cli-auth-broker.ts` globalThis Maps, Rust `cli_auth.rs` refresh/session, unmerged `fix/cli-human-grants` host transaction | The host transaction (spec frozen `fe62907e`) |
| Human session | Device-bound human session **and** legacy `hsm_principal_token` cookie + `PATCH /api/governance-session` stored binding + `~/.hsmii/company-os-tenants/<id>.env` | Device session |
| Owner authority | `company_agents.role IN ('owner','admin') AND adapter_type IS NULL` (SQL), `human_access` memberships (Rust-only checks), transport-bearer dormant-owner recovery, `HSM_COMPANY_OS_PLATFORM_PRINCIPAL_TOKEN` (cross-tenant `SCOPE_ANY`) | Memberships via DEFINER functions |
| Agent turn loop | `ProviderTurnExecutor` (AgentChat), `EnhancedPersonalAgent` loop (native worker), Next `agent-chat-server.ts`, `session_kernel` (dead), `coder_assistant::agent_loop`, `agent_core::AgentLoop` | `hsm-agent-runtime` driven by `session_kernel` (H-§) |
| Tool catalog | 5 Rust registries + TS MCP `tool-definitions.ts` | `ToolRegistry` behind the sealed contract |
| Content safety | Next `chat-safety-policy.ts` (TS) vs host guardrail contract | Host |
| Budgets | `company_agents.budget_monthly_cents`, gateway spend caps, `company_os_run_tree_budgets`, `agent_run_budget_usage`, dead `budgets` | One budget aggregate |
| Policy | `policy_rules` (edited by UI, read only by `/policies/evaluate` + intelligence signals, not admission) vs `company_autonomy_policies` (actually enforced) | `company_autonomy_policies`; delete or label `policy_rules` advisory |
| Append-only logs | Postgres journals vs filesystem NDJSON `DialogueStore` (`dialogue_store.rs`) vs Next JSONL turn log | Postgres |
| API contract | `hsm-api-contract` (Rust), `runtime-contract.ts` + `hsm-api-types.ts` (hand TS, 1.6K lines), `company-os-sdk` OpenAPI (unused), CLI scopes copied in 4 places | Generated TS from Rust or OpenAPI |
| HTTP servers | `hsm_console` vs `hsm-api`, `hyper-stigmergy`, `hypergraphd`, `conductord`, `teamd`, a2a, federation, `web/app` | `hsm_console` only |

---

## E. Invariants checklist

| Invariant | Enforced where | Tested? | Violated by |
|---|---|---|---|
| Humans cannot be general delegation grantors | SQL CHECK `company_delegations_active_identity_chk` (`20260930050000:7-24`) | sqlx (in-lib) | — |
| `*` scope never grantable; delegations narrow | DEFINER `company_delegation_grant*` + triggers | sqlx | — |
| Privileged `company_agents.role` needs owner | Guard trigger (`20260806180000`) | `tests/company_agents_privileged_role_guard.rs`, **not in CI** | — |
| Human membership/device approval by owner/admin | **Rust only** (`human_access/mod.rs`) | none | Direct runtime-role INSERT/UPDATE grants (C7) |
| Membership/device revocation | **none** | none | No route exists (C7) |
| Tool-call decider ≠ requester and is human | String compare `decided_by<>'run:<id>'` | `tool_call_approvals.rs:695` (run-string only) | Any `company_os:tools` principal (C4) |
| Outbound send needs a separate human approval, consumed with the send | `gateway.rs:799-863` same-tx `admit_approval_tx` (fixed since S-§) | `gateway.rs:1665` sqlx | Mailops path (S-§, out of repo) |
| Untrusted task notes are fenced | `task_note_fence.rs` | unit | `meta.kind=harness_overlay` bypass (C5) |
| MCP servers cannot read runtime secrets | Denylist `mcp_registry.rs:760-800` | Test asserts `GITHUB_TOKEN` **allowed** (`:2994`) | Any unlisted host var (C6) |
| Every company mutation has central or handler-owned admission | `require_company_mutation_admission` + inventory `--check` | Static scan, **red on HEAD** (C2) | Source-watch routes (guard held across handler) |
| Every handler-owned mutation writes a receipt | Receipt-coverage `--check` | Static scan, **red on HEAD** (C2) | 24 routes (some scanner misses) |
| Journals are append-only | `BEFORE UPDATE OR DELETE` triggers | `tests/append_only_event_ledgers.rs`, **not in CI** | — |
| State is rebuildable from journals | `company_rebuild_projection` | tests only; **0 prod callers** | Trigger-derived events (C11) |
| Task state transitions legal | `task_state.rs::can_transition_to` + vocab CHECK | unit | 47 raw writers (C12) |
| Unknown tool names fail closed | `effective_guardrails.rs:349-353` (AgentChat) | partial; `registry.rs:4037` branch untested | — |
| Kill switch stops running work | Admission + next-tool-call refusal only | partial | Running workers/leases (S-§) |
| Revoked principal token refused next request | `company_authenticate_principal_token` | `cli_auth.rs:476`, `http_ops.rs:8310` (SQL-inserted revoke) | — |
| CLI refresh token cannot act as access token | **none** | none | `resolve_cli_principal` accepts either (C10) |
| Console forwards only authenticated principals | per-route `verifyOperatorToken` | cli-auth-routes test **asserts the opposite** (and is not run) | `/api/cli-proxy` (C1), `yc-bench/run` |
| Route inventory == registered routes | regex scan over `src/company_os`, `src/console` | static | Legacy servers invisible (C14) |

---

## F. Structural recommendations (delete → freeze → move → split → gate)

**Delete**
1. The `cli-proxy` bearer injection, or gate it behind host token resolution (C1).
2. `web/company-console/app/api/agent-runs/interaction/route.ts`'s call to `/api/approvals/decide`. Once it has no caller, delete `src/api` approvals and the file `ApprovalService` from the product path (C10, D).
3. `cli-auth-provision.ts` and the `globalThis` grant maps, in the same PR that lands the host CLI-grant transaction (already decided).
4. `web/app`, `web/components`, `web/lib`, `web/package*.json` (the second Next app).
5. `RegistryToolFacade`, `hsm-agent-{adapters,bindings,web}`, `test_suite/`, `tests/test_*.py`, the root `package-lock.json` stub, and the root GLB/MP4/PNG duplicates.
6. Dead tables: `company_kpi_snapshots`, `company_kpi_targets`, `company_schedules`, `company_connector_operation_runs`, `company_sso_providers`, `operations_yaml_snapshots`, `budgets`. Drop them in one reviewed migration.
7. Local refs `wip/working-tree-snapshot-20260731` and `refs/wip/airflow-checkpoint-20260801-012644`, **after** rotating the bearer (C8).

**Freeze**
- `src/main.rs`, `hypergraphd`, `hsm-api`, `conductord`, `teamd`, `personal_agent`, and the research modules (`council`, `dks`, `dream`, `mirofish`, `federation`, `navigation`, …) behind `legacy-binaries`/`research-tools`.
- No new code goes there. Move them behind the feature in compile-verified slices.

**Move**
- `plans/`, `documentation/`, `knowledge_base/` go under `docs/` (or are marked historical). `life/` and `memory/` leave the product repo.
- The 8 compose/deploy files go under `deploy/`.
- The run-loop transition table moves TS → Rust. The CLI scope list moves into one generated artifact.

**Split**
- Human-access writes become DEFINER SQL functions with a revoke route (C7).
- Tool-call approval gets its own scope and a SQL-enforced requester/decider identity (C4).
- The event-sourcing dispatcher becomes table-driven (C16).

**Add test gates**
1. A CI job for all `tests/*.rs` and `crates/company-os-core` tests on Postgres (C3).
2. A console coverage contract so every `*.test.mjs` is wired (C3).
3. A `.gitignore` covering root `*.PNG`, `*.glb`, `:memory:*`, `Library/`, and the tool caches.
4. `pg_proc` manifest diff on a fresh DB (C16).
5. Runtime route dump compared against the classification JSON, replacing the regex scan as the source of truth (C2/C14).
6. `sqlx prepare` for the authority modules (C13).
7. `pgvector-sweep.sh` refuses when `$SWEEP_DB` equals the source DB (C19).

---

## G. Merge / review gates for `main`

These must be green on the committed tree:

1. `cargo check --workspace --all-targets` and `cargo test --lib` on Postgres (present).
2. **New:** `cargo test --locked --tests` + `-p company-os-core -p company-os-api` on Postgres (C3).
3. `company-os-mutation-auth-inventory.mjs --check` and `company-os-mutation-receipt-coverage.mjs --check`. **Currently red** (C2). Fix or rebaseline with per-route review before anything else merges. Remove the path filter, or make the job required.
4. `npm test` in `web/company-console` covering every `scripts/*.test.mjs`, plus `tsc`, plus `oxlint`. No lint job exists today.
5. `check-task-state-authority.sh` ratchet non-increasing (present). Target 0.
6. Auth review for any change touching `migrations/*grant*`, `human_access/`, `cli_auth.rs`, `work_package_api.rs` token/delegation paths, `tool_call_approvals.rs`, `mcp_registry.rs` credential resolution, `web/company-console/app/lib/{cli-*,company-access-broker,company-os-server-auth}.ts`, or any `app/api/**/route.ts` without `verifyOperatorToken`.
7. A migration diff check: no edit to an already-merged migration, and version timestamps ≤ merge date.

---

## H. What not to do (patterns in this tree that must not spread)

- **Client-composed authority.** Do not build a grant out of `POST /agents` + N × `POST /delegations` + 2 × `POST /principal-tokens` from the Console. One host transaction per authority change.
- **Lending the host bearer.** A proxy that validates the *shape* of a caller token and attaches the transport bearer turns every bearer-only route public (C1). The Console must never forward a credential it did not verify.
- **Deny lists as security boundaries.** Examples: MCP env_refs (C6), the Console catch-all proxy's 4–7-path deny list, `path.contains("/human-access/")` admission bypass. Use allowlists.
- **Separation of duties by string inequality** (C4). Identity invariants belong in SQL keyed on principal ids and kinds.
- **Rust-only guards on authority tables** when sibling tables use DEFINER functions (C7). One standard.
- **Trigger-derived journals presented as event sourcing** (C11). New aggregates append events first.
- **Redefining a shared SQL function per feature**, and splicing bodies via `pg_get_functiondef` (C16).
- **State machines in TS that write host state via generic PATCH** (C10).
- **A second agent runtime in the Next server.** New turn behavior goes in `hsm-agent-runtime`.
- **Gates that do not gate.** Path-filtered, non-required jobs; ratchets whose baselines drift red on main; tests not wired to any runner; tests that enshrine a hole (`cli-auth-routes.test.mjs:80-100`, `work_package_api.rs:5679`).
- **Future-dated or post-merge-edited migrations.**
- **Committing secrets to "snapshot" refs.** `wip/*` snapshot commits captured a live bearer.

---

## §11 note: docs that lie on this commit

- `docs/company-os/CANONICAL_PRODUCT_PATH.md:31` cites `agents/*/AGENTS.md`. None exist; `agents/` holds only 7 PNGs, deleted in the working tree.
- `CANONICAL_PRODUCT_PATH.md:9,83` names `external/company-os-desktop/apps/{zeron,gpuix}` as the canonical desktop. `external/` is gitignored, so a clean clone cannot follow the canonical path.
- `README.md:218` cites `memory/heartbeat_state.json`, which does not exist.
- `ARCHITECTURE.md` / `ARCHITECTURE.generated.md` describe the legacy stigmergic-hypergraph world (`world_state.ladybug.bincode`), not the Postgres Company OS spine.
- `config/company-os-runtime-grant-classifications.json:199` describes `ledger_checkpoints` as active. It has no callers.
- `docs/company-os/enterprise-90-day-readiness-pack.md:28` lists `company_sso_providers` as a schema foundation. The table has no code references.
- `.env.example` sets `DATABASE_URL=sqlite://./data/hsm.db`. The product is Postgres-only.
- `AGENTS.md`: every script and doc it references exists (checked by the organization sweep). It omits the other doc roots.

## Not done

- No build, test or runtime probe was run.
- C9, the human-access Rust-only checks (C7), the 24 missing receipts (C2) and the sweep-only counts were not individually re-read.
- `services/executor`, `vendor-cli-shim`, `coding_worker_runtime.rs` internals, `crates/companyos-device` and the out-of-repo mailops server were not reviewed here (for mailops see S-§).

---

## The three highest-leverage structural changes

1. **Make the host the only authority the Console can reach, and make CI enforce it.**
   - Land the one-transaction CLI grant route. In the same PR, delete `cli-auth-provision.ts`, the `globalThis` grant maps, the `cli-proxy` bearer injection and the `/api/approvals/decide` call.
   - Add a deny-by-default `middleware.ts`.
   - Move `RunLoopState` into Rust verbs.
   - This removes C1, C10 and most of section D's Console rows, and turns the Console back into a projection.
2. **Put every authority invariant in SQL, keyed on principal identity, and gate merges on the tests that already prove them.**
   - Build human membership/device DEFINER functions with revoke (C7) and a tool-call approval scope with SQL decider ≠ requester (C4).
   - Replace the MCP env denylist with an allowlist namespace (C6).
   - Wire all 46 sqlx test files and all console tests into required CI, and fix the two red gates first (C2, C3).
3. **Shrink the monolith to the product.**
   - Put everything not reachable from `hsm_console` (the legacy servers, research modules, second Next app, unused agent crates, `session_kernel`-or-wire-it) behind `legacy-binaries`/`research-tools`, or delete it.
   - Collapse to one tool registry, one provider client, one approval store and one worker loop.
   - Invert the direction of the three core aggregates (tasks, runs, approvals) so the journal is the write and the row is the projection.
