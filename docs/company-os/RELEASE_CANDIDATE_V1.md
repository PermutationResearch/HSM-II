# Company OS release candidate v1

Status: **adopted 2026-09-05; gate closed**. This document records the release
strategy and the binary gate that decides when the first supported product
ships. It does not replace [`supported-capabilities.json`](supported-capabilities.json)
(the desktop shell's capability ledger) or
[`CANONICAL_PRODUCT_PATH.md`](CANONICAL_PRODUCT_PATH.md) (the mechanical spine
contract); it sits above both and says what the *product* claim is.

## Release subject (decided 2026-09-15)

[ADR 0002](../adr/0002-release-subject-attended-console-alpha.md) fixes the
subject of this gate as the attended, allowlisted, browser-Console private
Alpha on dedicated infrastructure. The packaged Zeron desktop
([ADR 0004](../adr/0004-zeron-desktop-is-canonical.md)) and hosted
multi-tenant serving are preview and have their own gates. The 2026-09-15 platform-grade
review's finding ledger is in
[REVIEW_CLOSURE_LEDGER_2026-09-15.md](REVIEW_CLOSURE_LEDGER_2026-09-15.md).

## The decision

The next development cycle follows
[one workflow demonstrably better than agent + Markdown](WORKFLOW_VALUE_MILESTONE.md).
It prioritizes the existing Velora comparison and its five execution guarantees;
further platform expansion needs workflow evidence. The value milestone does
not replace or relax the release gates below.

Keep the broad architecture internally. Ship a deliberately narrow product:

```text
company setup
→ verified principal
→ install one pack
→ run one governed task
→ approve or escalate
→ verify result and receipt
```

The first release contains exactly:

| Component | Where | Release status |
| --- | --- | --- |
| Company OS API | `src/bin/hsm_console.rs` → `src/company_os/` | release candidate |
| Console for operators | `web/company-console/` | release candidate |
| Python and TypeScript SDKs | `company-os-sdk/python`, `company-os-sdk/typescript` | release candidate |
| Read-first MCP integration | `services/company-os-mcp-server/` (Remote MCP, read-only default) | release candidate |
| Gestion Velora reference pack | `packs/gestion-velora-property-management/` | release candidate |
| One or two fully measured workflows | the Velora board-minutes lighthouse ([`GESTION_VELORA_LIGHTHOUSE.md`](GESTION_VELORA_LIGHTHOUSE.md)) | evidence pending |

Everything else is **preview**, **developer-only**, or **research**. Nothing is
deleted; it is quarantined from the production path: not in production
navigation, not in the supported claim, not in the SDK surface. The spine
contract (`node scripts/product-spine-contract.mjs`) keeps the quarantine
mechanical.

## The gate

The release stays closed until every row is green in one
`bash scripts/company-os-market-readiness.sh` run. Each condition maps to a
gate the script executes; "started" never counts as "usable".

| Condition | Gate step | How it can pass |
| --- | --- | --- |
| Mutation-auth inventory passes with zero unexplained findings | `Mutation-auth inventory` (`node scripts/company-os-mutation-auth-inventory.mjs --summary --check`) | every mutation route carries central or handler-owned admission, or a reviewed classification in `config/company-os-mutation-auth-classifications.json`; lock-taking routes are registered handler-owned so the central guard cannot deadlock against them |
| TypeScript, lint, dependency boundaries green | `Console TypeScript`, `Console lint`, `Dependency boundaries` | no broad ignores; a frozen wrapper that changes needs a reviewed migration |
| API and Console readiness and smoke pass | `Company OS status`, `AgentChat endpoint gate`, `Workspace browser smoke` | health plus a real governed turn plus a rendered workspace, all authenticated the way a customer would be |
| Tenant-crossing and recovery tests pass | `bash scripts/company-os-sacred-loops.sh` against an isolated test database (see below) | the Postgres-backed proof suite; never against the operating database |
| Ten-case Velora lighthouse has independent evidence | `Velora lighthouse evidence` (`node scripts/gestion-velora-lighthouse.mjs --results …`) | operator-collected result records for all three arms; the tool never infers a missing measurement |
| Fixed-budget eval matrix | `Fixed-budget eval release matrix` | candidate and baseline `hsm.eval_release_matrix.v1` artifacts |

Evidence-only gates (lighthouse, eval matrix) fail when no evidence is
supplied. That is deliberate: a missing measurement is not a skip.

### Running the tenant and recovery proof suite

The sacred-loop suite seeds throwaway companies, so it must run on an isolated
database with **all five** lane URLs pointed at it. Overriding only
`HSM_COMPANY_OS_DATABASE_URL` leaves the migration lane on the operating
database.

```bash
U=postgres://hsm:hsm@127.0.0.1:5432/hsm_company_os_test
PATH="/opt/homebrew/opt/postgresql@16/bin:$PATH" \
HSM_COMPANY_OS_IGNORE_ENV_FILES=1 \
HSM_COMPANY_OS_DATABASE_URL=$U \
HSM_COMPANY_OS_MIGRATION_DATABASE_URL=$U \
HSM_COMPANY_OS_EXECUTOR_DATABASE_URL=$U \
HSM_COMPANY_OS_RECONCILIATION_DATABASE_URL=$U \
HSM_COMPANY_OS_READ_ONLY_DATABASE_URL=$U \
bash scripts/company-os-sacred-loops.sh
```

`psql` must be on `PATH`: the script uses it to prove the target holds no
operating companies before it seeds anything.

## Where the gate stands (2026-09-05)

Every readiness report must first capture a clean, machine-readable release
manifest with `node scripts/company-os-release-digest.mjs`. The manifest binds
the root, desktop, and SDK commits; the root tree digest; the MCP lockfile;
runtime-policy and provider configuration; the migration head; and the Velora
pack version. The market-readiness runner records that manifest as its first
gate and fails closed when any of those repositories is dirty.

The isolated database proof has one guarded entrypoint:
`HSM_RELEASE_LANE_RUN=1 bash scripts/company-os-release-lane-proof.sh`. It
requires the five URL-encoded lane passwords, refuses the operating database,
requires a clean release tree, and then delegates to the sacred-loop suite.

The canonical SQL/Rust write boundary is tracked in
`config/company-os-canonical-write-ownership.v1.json`; its contract test runs
before the broader readiness gates and fails when a mapped table loses a
source-grounded owner or an explicit SQL boundary.

| Gate | Result on this date | What it needs |
| --- | --- | --- |
| Mutation-auth inventory | 0 errors, 0 review-required on the working tree; the committed tree still carries the 13 unregistered lock-taking routes and 9 missing scope rules until the `http_ops.rs` registry change lands | commit the handler-owned registry and scope-rule additions |
| Console TypeScript | green | keep |
| Console lint | green | keep |
| Dependency boundaries | green on the working tree; the committed tree still fails on `scripts/company-os-provider-broker` (neither typed-dispatch nor frozen) and `scripts/company-os-provider-evidence-recorder` (44 lines against a 24-line launcher budget) | land the provider-broker migration and boundary config that fix them |
| Company OS status | green | keep |
| AgentChat endpoint gate | fails upstream with 502: the only company holding an adopted model uses `openrouter/stealth/ox-alpha`, which OpenRouter has retired (404) | adopt a live model for one company, or pin `HSM_COMPANY_ID` to a company with one |
| Workspace browser smoke | green once Playwright's Chromium is installed (`npx playwright install chromium` in `web/company-console`) | keep the browser installed on the gate host |
| Sacred loops | `hsm_company_os_test` is migrated to HEAD by the rebuilt binary; the runner's operating-company guard now assumes `hsm_company_runtime` before it reads (the runtime login is privilege-less by design, so the old guard failed "permission denied" on any correctly provisioned lane); the suite then stopped at `cargo-reliable`, which refuses `cargo test` with under 24 GiB free (7 GiB available) | free about 17 GB more, or accept the wrapper's documented override `HSM_CARGO_ALLOW_LOW_DISK_TEST=1` knowingly, then run the suite with the five lane URLs as shown above |
| Run lifecycle ledger | repaired 2026-09-05. `20260901020000` had added `cancel_requested_at`, `cancel_requested_by` and `reclaim_refusals` to `agent_runs_stored` with no event, so 3000 of 3002 runs disagreed with their ledger and the API could not record native-worker reclaim refusals ("run projection drift: event version 3") — refusals were happening without receipts. `20260905020000` wrote 3000 rebase events and fails closed if any run is still drifted; drift is now 0 of 3002 and the runtime is appending lifecycle events again | treat "a column added to an event-sourced projection needs a rebase event in the same migration" as a migration review rule |
| Company snapshot timezone | found and fixed 2026-09-05, and it was caused by the lifecycle rebase itself. `to_jsonb(row)` renders timestamps in the session timezone, so the snapshots `20260904080000` wrote from the migration session compared unequal to the same rows rendered by the runtime pool, and every company update failed with "company projection drift". The run ledger never had this because `20260810450000` gave it a timestamp normalizer; the company aggregate had only identity normalization. `20260905030000` adds the matching normalizer and composes it around the existing v2 identity normalization, normalizing on comparison so no historical row is rewritten. Its guard checks both the session timezone and UTC, and a dry run proved company updates succeed from both | after any rebase of a whole-row ledger, prove an ordinary update still succeeds from the runtime's own timezone, not just that the rows "look" equal |
| Table ownership | normalized 2026-09-05: 25 Company OS tables were still owned by the bootstrap role `hsm` rather than `hsm_company_migration_owner`, which is what made `20260904060000` fail "must be owner of table company_mcp_connectors". All are reassigned (428 tables now migration-owned, 0 bootstrap-owned) so the next migration that alters one does not stop mid-run. The startup normalization block only reassigns objects owned by the *session* user, which is why it never covered these | keep the startup block, but check for bootstrap-owned relations when a migration fails "must be owner" |
| AgentChat endpoint gate (binding) | green on 2026-09-05 with `HSM_E2E_HOST_MODEL` set: the probe takes its model from the harness running it (sent as a `zeron_selected` attended binding), prefers a company it holds a principal binding for, and falls back to a company's adopted model only when the harness supplies none. Its report records `worker_lane_exercised`: the API pairs the unattended native worker only with a Company-adopted binding, by design, so a harness-bound run proves the conversational and streaming lanes and the worker lane is proven only on a company that has adopted a model or through the harness's own execution lane | keep `HSM_E2E_HOST_MODEL` in the gate environment; decide per company whether unattended execution gets an adopted model |
| Operating database vs HEAD | resolved 2026-09-05: two applied checksums (`20260901070000`, `20260903020000`) matched no commit or worktree and were repaired forward after verifying every object they create exists; `company_mcp_connectors` was reassigned from `hsm` to the migration owner; `20260904080000` was rewritten to rebase the company ledger (138 rebase events, then 115 fixture reclassifications through the trigger) because the companies ledger stores whole-row snapshots and the 2026-08-23 columns had drifted every row; the database is at `20260905010000` and the runtime binary is swapped | restart the API on the swapped binary (`bash scripts/company-os-up.sh`); reassign the 25 remaining `hsm`-owned tables to the migration owner before the next migration touches one |
| Velora lighthouse | no result records yet | ten redacted cases through all three arms |
| Eval release matrix | no artifacts yet | candidate and baseline matrix runs |

## Three ways to run it

`localhost` is an implementation detail and a safety boundary, not a product
requirement. The chain today is:

```text
Browser → Next Console :3050 → Rust Company OS API :3847 → Postgres :5432
        → optional local model / executor / MCP services
```

| Mode | Who | What it looks like |
| --- | --- | --- |
| Developer | engineers | explicit localhost services, `bash scripts/company-os-up.sh`, ports visible |
| Desktop | customers on one machine | one packaged supervisor starts the API, database/runtime and UI; no port is ever typed |
| Hosted | teams, SDK users, Grok | Console, SDK or Remote MCP connect to one HTTPS Company OS endpoint; Postgres, workers and internal services stay behind the service boundary |

The startup script and the operator guide describe developer mode. That is
correct for them; the product launch experience must hide it.

## Grok

Grok never connects to localhost. Its chain is:

```text
Grok → HTTPS Remote MCP endpoint → internal Company OS API → worker + ledger
```

The Remote MCP server already enforces the boundary described in
[`COMPANY_OS_MCP_SERVER.md`](COMPANY_OS_MCP_SERVER.md): the server, not Grok,
holds the API bearer and company principal; every session is bound to one
company and a request naming another `company_id` is refused; the default tool
allowlist is read-only and any non-read-only tool additionally requires
`HSM_COMPANY_OS_REMOTE_MCP_ALLOW_MUTATIONS=1`; confirmation is always strict
and a model-supplied `confirm=true` is never human approval.

Read-first profile for the first release (the server's default; listed so the
claim is explicit):

```text
company_os_health, company_os_list_companies, company_os_get_company,
company_os_get_document_profile, company_os_dashboard, company_os_list_tasks,
company_os_get_task, company_os_list_agent_runs, company_os_run_story,
company_os_search_memory, company_os_list_approvals, company_os_show_approval,
company_os_verify_task, company_os_verify_run
```

Mutations are added one at a time, in this order, each behind
`HSM_COMPANY_OS_REMOTE_MCP_ALLOW_MUTATIONS=1` and an explicit
`HSM_COMPANY_OS_REMOTE_MCP_TOOLS` list, and each only after its receipt path is
verified end to end:

1. `company_os_create_task` (bounded input; idempotent through `dedupe_keys`).
2. `company_os_execute_task` (requires a caller-stable `idempotency_key`).
3. approval decisions.

If Grok runs *inside* Company OS, it uses the native worker and `ToolRegistry`
directly; a second MCP hop is not added.
