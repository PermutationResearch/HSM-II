# Repository structure review, delta: HSM-II / Company OS (2026-10-01)

**Target:** `main` at `c8ca7073`.

**Base report.** This is a delta on `claudedocs/REPO_STRUCTURE_REVIEW_2026-09-30.md` (target `9bbde2c6`). That report is cited as **R-Cn** and is not repeated here. Main moved only two commits since then:
- `20068b00` changes one line in `web/company-console/app/lib/hsm-queries.ts`.
- `c8ca7073` adds one migration.

Every file cited by R-C1, R-C2 and R-C4…R-C10 is byte-identical at HEAD [verified: `git diff --quiet 9bbde2c6 HEAD -- <paths>`].

**What this delta adds:**
1. The paths R left unreviewed: device daemon, IDA broker, credential/DB/pack/provider CLIs, installer, executor, vendor CLI shim, coding-worker runtime, harness services and credential gateway.
2. The fix-branch topology. 43 unmerged local branches carry fixes for R's findings, several of them more than once.
3. A status line for every R finding at HEAD.

**Method:**
- Two read-only sonnet sweeps, reading only via `git show HEAD:`.
- The reviewer then re-read every P0 and the load-bearing P1 lines.
- The two CI gates were re-run on a clean `git archive HEAD` export.
- Nothing was built and no test or runtime probe ran.
- `git status --porcelain` was hashed before and after the review.

**Claim status:**
- **[verified]**: re-read at HEAD in this session.
- **(sweep)**: cited by a sweep and not re-read.
- **UNVERIFIED**: an inference nobody confirmed.

---

## A. System one-liner

The Postgres control plane is still the best-engineered thing in the tree. The newly reviewed execution plane hands a model-driven process a host-wide shared control token and lets the model choose its sandbox's readable root. Meanwhile the fixes for the 09-30 findings sit in 43 unmerged branches, three of which fix the same red gate three different ways, and main is still red on that gate.

### Design envelope delta

| Stress case | 09-30 verdict | Change at HEAD |
|---|---|---|
| Multiplexed workspace | Partial | **Worse.** One `HSM_EXECUTOR_CONTROL_TOKEN` is shared by the executor, both harnesses, the console, the host and every vendor-lane CLI. The executor ignores the company header (N4). |
| Remote driver | No | Unchanged on main. The fix exists on `fix/cli-human-grants` (deletes `cli-auth-provision.ts`) and on `fix/lb1-lb2-trust-boundary` (binds the proxy). These are two different fixes for R-C1/R-C10, neither merged (N3). |
| Spectator / audit | Partial | The vendor MCP evidence journal that the host ingests is written inside the sandbox it is evidence about (N5). Executor state is memory-only. |
| Factorio | No | **Worse.** A prompt-injected vendor CLI has the executor control token in its env and on disk (N1). Its `execute` tool takes a model-chosen `cwd` that becomes the sandbox's readable root (N2). |

---

## B. Tree map, added rows

| Path | Role | Owns truth? | Trust boundary | Risk |
|---|---|---|---|---|
| `services/executor/` (48 files) | Code execution, tool relay, elicitation, MCP stdio server | Execution evidence and elicitation status, **memory only** | Shared control bearer; Seatbelt/Landlock workers | **High** (N1, N2, N4) |
| `services/vendor-cli-shim/` (14) | Translates host runs into Claude Code / Codex invocations | No | Inherits the full env; writes MCP config with the token | **High** (N1) |
| `src/company_os/coding_worker_runtime.rs`, `vendor_cli_lane.rs` | Host coding lane: env clear, Seatbelt, vendor tier | Run, frames, evidence ingest | Hardened tier: env-cleared. Vendor tier: control token, provider key, `(allow network*)` | Medium (N1, N9) |
| `src/company_os/rlm_repl.rs` | Host to executor RLM bridge | Run state | Registers a source carrying the **host-wide company bearer** in executor memory | Medium (N4) |
| `services/claude-harness`, `services/agent-chat-harness` | CLI and stream bridges | Session bridge | Shared control token. `claude-harness` env is a 4-name denylist (sweep) | Medium |
| `services/company-os-credential-gateway` | OpenRouter proxy | No | Binds `0.0.0.0`; one shared `hsmgw_` bearer; no per-company attribution (sweep) | Low–Medium |
| `crates/companyos-device` | Local daemon running Claude Code / Codex under `policy.yaml` | Local sessions. Device id is a self-asserted UUID | Same uid, 0700 spool | Medium (N8) |
| `crates/companyos-ida-broker` | IDA Pro host lease broker. **Not** an identity broker | Local leases | Unix socket plus peer uid | Low. Global mutex held across a 90 s launch (sweep) |
| `crates/company-os-credentials` | Resolves the 0600 binding file | No | Local files | Low. Plaintext, symlink-check TOCTOU (sweep) |
| `crates/company-os-db-cli` | `pg_dump`/`psql` backup and restore | No; runs as a privileged role | DB URL plus artifacts | Medium (N6) |
| `crates/company-os-provider-broker-cli` + `scripts/provider-broker-implementation` (2,638 lines of bash) | Provider launch broker; verifies the signed run grant | **The bash script holds the authority** | Env plus signed grant | Medium (N7) |
| `crates/company-os-provider-evidence-cli` | Posts readiness evidence | No. Host re-derives time and grant | Loopback | Low. This is the model narrow adapter |
| `crates/hsm-agent-cli` | ACP adapter | No. Authority comes from env | Parent env | Low. Holds no credentials |
| `crates/company-os-pack-cli` | Offline pack tooling | No | Local files | Low |
| `packaging/companyos/` | Installer, launchd and systemd units | No | Signed bundle | Medium (N10) |

---

## C. Findings

### Status of the 09-30 findings at HEAD

| R finding | On main at `c8ca7073` | Fix lives on | Fix verified? |
|---|---|---|---|
| R-C1 cli-proxy lends bearer | **Open** (file unchanged) | `fix/lb1-lb2-trust-boundary` (proxy read binding), `fix/cli-human-grants` (device-session authorize; deletes the provisioner) | lb1-lb2: in `fix/cos-delta-p0s`, Rust UNVERIFIED (memory). cli-human-grants: 33 commits behind main |
| R-C2 two gates red | **Open** [verified: both `--check` exit 1 on a clean export. Auth: 3 errors, all source-watch. Receipts: 24 missing, universe 245→276] | **Three** independent fixes (N3) | `fix/red-ci-gates` commit message claims both gates exit 0 (not re-run here) |
| R-C3 sqlx/console tests not in CI | Open | `fix/infra-review-p0s` 533fc20b (lib sqlx job) is **already on main as a patch-equivalent** [verified: `git cherry`]. The `--tests` job for the 43 files is on no branch found | — |
| R-C4 tool-call decider | Open | `fix/cos-delta-p0s` (human-only deciders, migration 20261001100000, triggers on 11 tables); AG-3 ×3 wip branches | UNVERIFIED (not compiled; migration 100000 not proven) |
| R-C5 overlay fence bypass | Open | `fix/cos-review-gaps-2026-10-01` 4ecfee1f ("render only promoted harness overlays") | UNVERIFIED |
| R-C6 MCP env denylist | Open | `fix/cos-delta-p0s` (`env_refs` into trust digest) **only**. The denylist itself is unchanged | No allowlist on any branch found |
| R-C7 human authority Rust-only | Open | `fix/human-access-principal-guard` only classifies two routes for the inventory. No DEFINER functions or revoke route on any branch found | — |
| R-C8 bearer in local refs | **Open** [verified: the current `company-os-api.bearer` blob is still in `75fef388` and `78329726`; the value was not printed] | — | Rotation is the operator's call |
| R-C9 dormant-owner recovery via bearer | Open | none found | — |
| R-C10 Console second authority | Open | `fix/cos-delta-p0s` (decide route repointed), `fix/cli-human-grants` (provisioner deleted) | UNVERIFIED |
| R-C11…C19 | Open | Partial: the src-review branch deletes some dead modules (167 commits, 138 behind) | — |

### New findings

#### P0

**N1. The vendor-lane CLI is handed the host-wide executor control token, in its env and on disk.** [verified]
- **Where:**
  - `vendor_cli_lane.rs:475-491` puts `HSM_EXECUTOR_CONTROL_TOKEN` into `injected_env`.
  - `coding_worker_runtime.rs:2757-2778` `env_clear()`s the worker, then adds `injected_env` to the vendor tier. The comment calls this "the executor control token the CLI's MCP tool source needs."
  - The shim reads it into the MCP server's env (`vendor-cli-shim/src/index.ts:280-286`). It then `spawn(provider.binary, argv, {cwd, stdio})` with **no `env`** (`:378`), so Claude Code / Codex inherit it.
  - The Claude Code provider writes it into `mcp-config.json` (`providers/claude-code.ts:84-95`). The Codex provider writes it into `config.toml` (sweep: `providers/codex.ts:64-88`).
- **Failure mode:**
  - The token is not per-run or per-company. The same secret authorizes the executor, both harnesses, the console's executor calls and the host bridge (sweep: `executor_bridge.rs:133,604`, `claude-harness/server.ts:57`, `agent-chat-harness/server.ts:25`).
  - A prompt-injected CLI can call `/execute`, `/mcp`, `/resume`, `/code-mode/session` and `/elicit/respond` directly. The vendor lane's own profile allows the network (`coding_worker_runtime.rs:806,906` (sweep): `(allow network*)`).
- **Structural meaning:** the hardened tier got `env_clear` right. Then the vendor tier re-injected the one credential that turns the executor into a cross-tenant service.
- **Minimal fix:**
  - The host mints a per-run executor token bound to `run_id` and `company_id`, and the executor checks that binding.
  - The shim spawns the CLI with an explicit env that strips `HSM_EXECUTOR_*`.
  - The MCP server gets the token on an inherited fd, never in a config file in the writable scratch tree.

**N2. The executor sandbox's readable root is whatever path the model names.** [verified]
- **Where:**
  - The MCP `execute` tool exposes `cwd` and `timeout` as model arguments (`executor/src/mcp-server.ts:77-82`). Its description claims "defaults to task workspace".
  - In fact `sandbox.ts:546-547` uses `req.cwd ?? process.cwd()` and `req.timeout ?? 30_000`, with no cap and no allowed-root check.
  - `sandbox.ts:385-393` passes `cwd` as `workspaceRoot` to `resolveKernelSandbox`.
  - `kernel-sandbox.ts:215-219` emits `(allow file-read* (subpath "<cwd>"))` for the `read-only` profile.
  - `/code-mode/session` and `/python/session` take `workspaceRoot` from the body the same way (`server.ts:435,486`), canonicalized but not confined.
  - The in-language check `validateSandboxUserCode` (`sandbox.ts:265-306`) is an identifier denylist. The code says the kernel profile is the real boundary, and that boundary's root is model-chosen.
- **Failure mode:**
  - `execute({cwd: "~/.hsmii"})` makes the transport bearer and every tenant binding file readable to the worker. The same holds for `~/.ssh` or the repo-root `.env`.
  - The transport bearer is a cross-tenant read credential and dormant-owner recovery authority (R-C1, R-C9).
  - Whether user code can turn "readable" into "read" despite the identifier denylist was **not executed** (UNVERIFIED). The design gives no second line.
- **Minimal fix:**
  - The executor binds each execution to an allowed root at registration: the run's clone, chosen by the host and never by a request field.
  - It rejects any `cwd` that does not canonicalize under that root.
  - It clamps `timeout`.
  - Remove `cwd` from the model-facing tool schema.

#### P1

**N3. The fixes for R's findings are a second, unmerged codebase, with duplicate fixes per finding.** [verified]
- **Size:** 43 local branches are not merged into main, and there are 37 worktrees. The structure:
  - **C2 is fixed three ways.**
    - `fix/red-ci-gates` (d07a8525): rewrites the receipt scanner's name resolution, adds 24 classifications, rebaselines 245→287/283/4.
    - `fix/source-watch-handler-owned-routes` (9660f8cf, +8 lines in `http_ops.rs`).
    - `fix/source-watch-handler-owned-admission` (+6 lines in `http_ops.rs`, merged into `fix/cos-delta-p0s`).
    - `fix/human-access-principal-guard` classifies two more routes, which `fix/red-ci-gates` also classifies.
    - Each edits `scripts/company-os-mutation-auth-inventory.mjs` and `http_ops.rs`.
  - **"hsm_console refuses rootless tool paths"** exists as two different, unmerged commits: `fix/review-p0s` a0f352d8 and `fix/infra-review-p0s` 9a23f6c6. Both branches are about 145 behind main, and three of their sibling commits are already on main as patch-equivalents [verified: `git cherry`].
  - **AG-3 model-backed authority** has three `wip` branches (`fix/ag3-adapter-type-guard`, `-remaining-gaps`, `-token-routine-guards`, all 138 behind) plus `principal_is_model_driven_tx` on `fix/cos-delta-p0s`.
  - **Containment.** `fix/cos-review-gaps-2026-10-01` contains `fix/cos-delta-p0s`, which contains `harness-gaps-wave1`, `lb1-lb2`, `buyer-gaps` and `source-watch-handler-owned-admission`. Three of its commits are titled `wip: … (Rust unverified)`.
  - **Dead branch.** `fix/ledger-roles-linked-sequence` is fully landed (patch-equivalent to `c8ca7073`).
- **Hot files:** `src/company_os/http_ops.rs` is modified by **9 independent lineages**. `work_package_api.rs` and `mod.rs` are modified by 6 each, `agents.rs` and `hsm_console.rs` by 5 each.
- **Failure mode:**
  - Whichever lineage merges first makes the others conflict, or worse, merge cleanly with a second classification of the same route.
  - The C2 ratchet baselines cannot be right on more than one branch.
  - "Fixed" in the memory and bead ledger means "fixed on a branch nobody compiled".
- **Minimal fix:**
  1. Freeze new fix branches.
  2. Pick one lineage per finding: `fix/red-ci-gates` for C2, `fix/cli-human-grants` for C1/C10-CLI, and `fix/cos-review-gaps` as the integration base.
  3. Delete the duplicates and `fix/ledger-roles-linked-sequence`.
  4. Merge in the order gates → authority → features, each merge compiled and gate-green on its own.

**N4. The executor is tenant-blind, and the host parks the host-wide company bearer in its memory under a guessable id.**
- **Tenant headers are parsed and ignored (sweep).** `parseCompanyOsExecutorIdentity` reads `companyId`, `effectClass`, `credentialRef` and `idempotencyKey` (`mcp-http.ts:94-132`), but `server.ts:357-361` uses only `executionId`.
- **The bearer is parked in executor memory.** [verified] `rlm_repl.rs:1553-1580` registers an execution-scoped source whose headers include `Authorization: Bearer <company_bearer()>`, the transport bearer.
- **Its key is guessable.** [verified] The execution id is `rlm-{task_id}-{run_id}` (`:681`).
- **Failure mode:** any holder of the control token (see N1) who knows a task and run id can execute against that overlay and reach `/rlm-tools` with host-bearer authority (sweep: overlays live up to 65 min, `source-registry.ts:22`).
- **Fix:**
  - The source carries only the per-run bridge capability, never the transport bearer.
  - The executor generates opaque execution ids.
  - The executor checks that the header company equals the company bound to the overlay.

**N5. The vendor MCP evidence the host ingests is written by the party it is evidence about.** (sweep)
- **Where:** `executor-mcp-evidence-*.jsonl` lives in the run's scratch tree. It is unsigned JSONL appended by the MCP server inside the CLI's sandbox (`mcp-run-evidence.ts:55`) and ingested by the host (`coding_worker_runtime.rs:1274, 2819-2853`).
- **Failure mode:** Codex runs `danger-full-access` inside the lane (`codex.ts:76`), so the CLI can write that file.
- **Fix:** the host pulls evidence from executor-owned state, or the records carry an HMAC whose key never enters the sandbox.
- UNVERIFIED: whether the host cross-checks executor-side evidence.

#### P2

**N6. `company-os-db-cli restore` executes unsigned SQL artifacts.** [verified]
- **Where:**
  - `run_psql_file` runs `psql <url> -v ON_ERROR_STOP=1 -f <file>` (`main.rs:339-345`). The `.gz` path runs `gzip -dc | psql` under `sh -c` (`:310-322`).
  - `psql -f` honours `\!` meta-commands.
  - The artifacts have no checksum or signature, and there is no `--single-transaction`.
  - The target URL with its password is in argv (`pg_dump --dbname <url>`, `:212-213`; `psql <url>`).
  - The fallback is `postgres://hsm:hsm@127.0.0.1:55432/hsm_company_os` (`:28`, `:143`).
  - Post-restore verification is only the role graph plus "public tables > 0" (`:325-333`): no journal hash-chain or migration-checksum check.
- **Fix:**
  - Sign the backup pair and verify before restore.
  - Use `-1`.
  - Pass the URL via `PGPASSFILE` or env.
  - Remove the default URL.
  - Add a ledger verify step.

**N7. The provider broker's signed-grant check is ceremonial against its actual caller.** [verified]
- **Where:**
  - `provider-broker-implementation:195-201` takes the Ed25519 verifying key from `HSM_RUN_CAPABILITY_VERIFYING_KEY` **before** the 0600 key file.
  - The grant and signature also arrive by env (`:186-187`).
  - The broker then hands the MCP sidecar the 0600 binding and bearer file paths (`:399-422`). The sidecar executable is env-selectable via `COMPANY_OS_BROKER_MCP_SERVER_EXECUTABLE`.
- **Why P2, not P1:** the caller runs as the uid that owns those 0600 files, so the env override crosses no privilege boundary that `cat` does not. The signature is checked against an env-chosen key, so it proves nothing.
- **Structural problem:** 2,638 lines of bash own provider-launch authority. The Rust crate only validates argv (`company-os-provider-broker-cli/src/main.rs:41`).
- **Fix:**
  - Pin the key (file or compiled-in), drop the env override, and bind grant principal = binding principal.
  - Move the authority into the Rust crate, or delete the signature and say the boundary is the uid.

**N8. Device identity is a third authority, and device policy is advisory.** (sweep)
- **Identity:**
  - `companyos-device` writes a bare UUIDv4 `device-identity.json` with no keypair (`lib.rs:139`).
  - The host already has `human_devices` with Ed25519 keys (`20260831030000`) and `runtime_daemon_credentials` (`20260731100000`).
  - `companyos enroll` is a fail-closed stub (`main.rs:440-471`), and `login`/`logout` are stubs (`:43-48`).
- **Policy:**
  - `policy.yaml` is a user-owned file read at launch (`harness_runtime.rs:111-128`).
  - The comment "nothing … can route around it" (`:376-379`) is false against the user it constrains.
  - No test covers `root_allowlist`, `allowed_model_providers` or gateway env stripping.
- **Credential-file hygiene** (0600, owner, no symlink) is implemented four times: Rust `company-os-credentials`, the bash broker, TS `services/company-os-mcp-server/src/cli-auth.ts`, and `scripts/company-os-resolve-binding.sh`.
- **Fix:**
  - Device enrollment binds to a `human_devices` keypair. Do not add a fourth identity.
  - Label `policy.yaml` as advisory in code and docs.
  - Keep one credential-file reader and have the others shell out to it.

**N9. Network egress is coarse in both sandboxes.**
- **Vendor lane:** `(allow network*)` (sweep).
- **Executor worker:** `(allow network-outbound (remote ip "localhost:*"))` (`kernel-sandbox.ts:229-234` [verified]). That reaches the host API, Postgres, the credential gateway and the harnesses, not just the executor port.
- **Linux:** the ordinary executor profile has no seccomp network deny (sweep: `native/linux-sandbox/src/main.rs:922-924`).
- **Fix:** pin to `localhost:<executor port>`, and route vendor egress through a proxy that knows the provider origin.

**N10. Executor approvals are prose.** [verified]
- **Where:**
  - `resume` is a model-callable MCP tool whose only guard is its description: "Call this ONLY after the operator has explicitly approved" (`mcp-server.ts:95-101`).
  - `/resume` accepts any control-token holder (sweep: `server.ts:263-275`).
  - The RLM path passes `allowInteraction:false` and is safe (sweep).
- **Effect:** this is a fifth approval store (memory-only elicitations), beside R-D's four.
- **Fix:** do not expose `resume` to the model, and send `allowInteraction:false` from the MCP path.

**N11. Installer trust pin comes only from env.** (sweep)
- **Where:**
  - `install.sh:77-79` fails closed without `COMPANYOS_RELEASE_KEY_SHA256`, but the documented one-liner never sets it (`docs/companyos-device/EMPLOYEE_INSTALL.md:6,12`). Either the doc path always fails, or the published script is rewritten from the bundle's own origin (UNVERIFIED).
  - The signed manifest binds files, not version or channel, so a rollback to an older signed bundle is possible.
  - The enrollment token is in argv.
- **Test:** `companyos-device-contract.test.mjs` greps the script text. It would not catch broken verification.

#### P3

**N12. Migration order now differs between fresh and upgraded databases, deliberately.** [verified]
- `20260728005000__vcs_linked_sequence_owner_prestep.sql` was added on 09-30 and is back-dated two months. It runs before `20260728010000` on fresh installs, and late (as a guarded no-op) on upgraded ones, relying on sqlx applying unapplied versions out of order (`company-os-core/src/database.rs:95-97`, no `ignore_missing`).
- This is the right way to avoid editing an applied migration. Together with R-C16's 46 future-dated versions, though, the schema is now a function of the database's history.
- R-§F's `pg_proc`/schema manifest diff (fresh DB vs upgraded DB) moves from nice-to-have to the only proof that the two converge.

**N13. Execution-plane tests are not in CI.** (sweep)
- Executor tests run only via `scripts/nanocodex-parity-eval.sh:89`.
- No workflow runs the `vendor-cli-shim`, `claude-harness` or `agent-chat-harness` tests.
- No test asserts N1 (token absent from the CLI env) or N2 (`cwd` outside root refused).

**N14. Device daemon robustness.** (sweep)
- `events.jsonl` is uncapped, and `attach` returns the whole file over IPC.
- `kill(-pid)` is sent from a persisted `session.json` after a restart (process-group reuse).
- `doctor --fix` runs `npm install -g` unpinned.
- One failed response write ends the daemon (`daemon_runtime.rs:243`).

---

## D. Dual authorities, added rows

| Concept | Competing owners | Should win |
|---|---|---|
| Executor authority | One `HSM_EXECUTOR_CONTROL_TOKEN` held by the executor, `claude-harness`, `agent-chat-harness`, the console, the host bridge **and every vendor CLI** | Per-run tokens minted by the host |
| Sandbox root | Host-chosen clone (coding-worker lane) vs request `cwd`/`workspaceRoot` (executor) | Host-chosen, bound at registration |
| Execution evidence | Executor memory store (cap 1,024), sandbox-written JSONL, host `execution_log` | Host-pulled from executor-owned state |
| Approvals (5th) | Executor elicitation/`resume` (memory) | Host `company_approval_requests` |
| Device identity | `device-identity.json` UUID, `human_devices` (Ed25519), `runtime_daemon_credentials`, Statica `device_id` | `human_devices` |
| Credential-file policy | Rust crate, bash broker, TS MCP server, shell resolver | One Rust reader |
| Provider launch authority | `provider-broker-implementation` bash (2.6K lines) vs `company-os-provider-broker-cli` (argv only) | Rust |
| Fix for each finding | 2–4 unmerged branches per finding (N3) | One lineage per finding |

## E. Invariants checklist, added rows

| Invariant | Enforced where | Tested? | Violated by |
|---|---|---|---|
| Model-driven processes never hold host or control credentials | Hardened tier `env_clear` (`coding_worker_runtime.rs:2757`) | Executor sandbox env allowlist tested (sweep) | Vendor tier `injected_env` (N1) |
| Sandbox readable root ⊆ run workspace | **none** in the executor | none | Request `cwd`/`workspaceRoot` (N2) |
| Executor work is company-scoped | **none** | none | Shared token; ignored `companyId` (N4) |
| Evidence is not writable by its subject | **none** | none | Scratch-tree JSONL (N5) |
| Executor resume needs a human | Tool description text | none | Model-callable `resume` (N10) |
| Restore artifacts are authentic | **none** | none | Unsigned `psql -f` (N6) |
| Provider launch grant is verifiable | Ed25519 check against an env-overridable key | argv-shape tests only | `HSM_RUN_CAPABILITY_VERIFYING_KEY` (N7) |
| Device policy constrains the device user | User-owned `policy.yaml` | deny-list unit test only | The user (N8) |
| Fresh DB schema == upgraded DB schema | **none** | none | Out-of-order and future-dated migrations (N12, R-C16) |
| One fix per finding on main | **none** | — | N3 |

## F. Structural recommendations, delta

**Delete**
- `fix/ledger-roles-linked-sequence`, as already landed.
- Of each duplicate pair in N3, the losing branch: keep `fix/red-ci-gates` over the two source-watch branches, and keep one of `review-p0s`/`infra-review-p0s`.
- `cwd`/`timeout` from the model-facing `execute` schema, and `resume` from `EXECUTOR_TOOLS`.
- The transport bearer from the `rlm_repl` executor source headers.

**Freeze**
- New `fix/*` branches against a finding that already has a branch.
- New `wip: … (unverified)` commits as merge bases.

**Move**
- Provider-launch authority from bash into `company-os-provider-broker-cli`.
- Credential-file hygiene into `company-os-credentials` only.

**Split**
- `HSM_EXECUTOR_CONTROL_TOKEN` into:
  - an operator/admin token for the host and console;
  - per-run tokens bound to `run_id`/`company_id`, minted by the host and checked by the executor.

**Add test gates**
1. An executor test proving that `cwd` outside the registered root is refused. It must go red without the fix.
2. A vendor-lane test proving the CLI child env and its written MCP config contain no `HSM_EXECUTOR_CONTROL_TOKEN`.
3. A CI job running `services/executor`, `vendor-cli-shim`, `claude-harness` and `agent-chat-harness` tests.
4. A fresh-vs-upgraded schema manifest diff (N12).

## G. Merge gates, delta

R-§G stands. Add:
1. **Branch hygiene before merge:** `git cherry main <branch>` shows no `-` commits, so nothing is already landed; no other unmerged branch touches the same route classification; and no `wip:` commit is in the range.
2. **Execution-plane auth review** for any change to `vendor_cli_lane.rs`, `coding_worker_runtime.rs` env construction, `rlm_repl.rs` source registration, `services/executor/src/{server,sandbox,kernel-sandbox,mcp-server,mcp-http}.ts` or `services/vendor-cli-shim/src/**`.
3. The four new tests in §F.

## H. What not to do, added

- **Re-injecting a shared secret after `env_clear`.** Clearing the env and then adding the most powerful token back by name is worse than an inherited env, because it reads as reviewed.
- **Letting a request field choose a sandbox's root.** The root is part of the grant, not the call.
- **Parking a host-wide credential in a sidecar's memory** under an id the caller can compute.
- **Treating the subject's own log as evidence.**
- **Approval by tool description.**
- **One branch per review pass.** Fixing the same finding again from each review session yields N divergent fixes and zero fixes on main.
- **Signature checks against a caller-chosen key.**

---

## Not done

- Nothing was built, tested or executed. N2's end-to-end read of `~/.hsmii` was **not attempted**.
- `fix/red-ci-gates`' claim that both gates exit 0 was not re-run.
- `fix/cos-delta-p0s` and `fix/cos-review-gaps-2026-10-01` remain uncompiled (per the session memory).
- Not reviewed: host-side `integration_executor.rs` same-transaction consume, the `services/company-os-mcp-server` strict mode (R-§B row), and whether the vendor lane is enabled in the default launcher.

---

## The three highest-leverage structural changes

1. **Collapse the fix branches into one merge train and turn main green.**
   - Merge `fix/red-ci-gates` first, so the gates are true.
   - Then `fix/cli-human-grants`, then one integration branch for the rest, each compiled and gate-green.
   - Delete the duplicates and the already-landed branches.
   - Until this happens, every new review re-reports R-C1…C10 as open, and each review pass adds another branch.
2. **Make execution-plane authority per-run and host-minted.**
   - Split `HSM_EXECUTOR_CONTROL_TOKEN`.
   - Bind every execution's readable root and company at registration.
   - Strip the transport bearer from executor sources.
   - Pull evidence instead of trusting scratch-tree JSONL.
   - This closes N1, N2, N4, N5 and N10 together, and it is the same "host owns authority" rule R applied to the Console.
3. **Retire the ceremonial boundaries or make them real.**
   - Provider-grant signatures checked against env keys (N7), advisory device policy (N8) and installer pins supplied by env (N11) each either get a real anchor (pinned key, keypair enrollment, baked fingerprint) or are relabelled as uid-boundary conveniences.
   - A boundary that the docs claim and the uid already defeats is the most expensive kind: reviewers spend time defending it while the actual boundary goes unexamined.
