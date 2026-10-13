# Market Desk for many users: design (2026-10-13)

Status: decision document. Nothing here is built or deployed beyond what `PRODUCT.md` describes. Not legal advice.

## Verdict

Do not host Market Desk for other people yet. There are two blockers, and neither is code in this package:

1. **Legal.** Sending trade ideas to other people can be regulated advice. Our own research note flags CSA/CIRO 31-369
   for signal products, and Robinhood stock tokens are not offered to US persons
   (`docs/research/2026-09-30-robinhood-chain-stock-arb-routes.md`). Get counsel's answer first.
2. **Shared-hosting isolation is unproven in Company OS.** The threat model rates a missing tenant predicate as
   "**Critical open risk for shared hosting**" (TM-03, `docs/security/company-os-threat-model.md:166`). It says Company
   OS "MUST NOT claim shared-hosted Beta or GA until TM-03, TM-08, and TM-20 are closed" (lines 266-269). It may
   continue as "constrained local/dedicated Alpha".

So the path is: **Phase A, one dedicated instance per user**, which is allowed today. Then **Phase B, shared hosting**,
only after counsel's answer and closure of those three threats.

## The boxes

| Box | Phase A: dedicated per user | Reuse candidate in this repo (evidence) | Gap |
|---|---|---|---|
| **Agent loop + scheduler** | `./desk research` and `./desk postmortem` run on that user's machine or VM, scheduled by launchd or cron | `src/company_os/daemon_scheduler.rs`: a 60 s trigger loop with a persisted `last_fired_at`, so a restart does not double-fire. `company_capacity.rs`: `daily_budget_cents`, `kill_switch`, `max_concurrent_runs`. `spend.rs`, `run_tree_budget.rs`: USD ceilings per run | Those caps sit on Company OS's model gateway and are keyed by company. Our agents run through `claude -p`, so **no spend cap applies to them yet**. `background_jobs.rs` does not survive a restart, so it is not a queue |
| **Tool router / policy** | `desk.mjs` per-job allowlist with `--permission-mode dontAsk`. Verified live 2026-10-13: an allowed command ran and `ls /` was refused | `tool_catalog.rs`: FORBIDDEN decisions with refusal receipts. `tool_call_approvals.rs`: digest-bound, single-use, expiring grants | No per-plan allowlist anywhere. No "never place orders" rule in Company OS (no broker code exists there), so that rule lives in `desk.mjs` and the intake gates |
| **Execution sandbox** | Not needed. Agents run fixed CLI commands, not their own code | `services/executor`: kernel sandbox, Seatbelt on macOS, Landlock + seccomp on Linux (`docs/company-os/EXECUTOR_KERNEL_SANDBOX.md`) | Process-level, not a VM per run. Adopt it when agents start writing backtests |
| **Durable memory** | Done: `~/.market-desk/harness.sqlite`, 0600 in a 0700 home, verified daily snapshots, migration that never forks history (`desk-home.mjs`) | `services/companyos-durable`: private per-user SQLite "outside the checkout" (README:5-6). Same idea as ours | Not encrypted by us; we rely on FileVault. Hosted use needs per-user keys. The repo's `enc:v2` envelopes (`docs/security/key-management.md`) cover credentials only |
| **Credentials** | Each user connects **their own** Robinhood account to **their own** agent client. We never hold broker tokens | `credential_service.rs`: connector OAuth with refresh and `enc:v2` storage | Use it only if we ever must hold a token. Holding none is the safer design |
| **Access** | Market data is public, so one shared Arb Radar gateway with per-user keys and stake tiers (exists) is safe. Journals stay per instance | Company OS RLS (`crates/company-os-core/src/tenant.rs`, 271 RLS statements in `migrations/`) | The tenant is a *company*. A user would be a company of one, and TM-03 still blocks sharing a database |

## A design problem to solve before Phase B

Evidence ids are **local**. The intake checks each cited observation against the user's own store. In Phase A every
instance runs its own collector, so ids match. But N instances would hit the same rate-limited public RPCs and APIs
N times. Phase B needs **one shared collector**, whose observations carry global ids that every user's gate can check,
while journals stay per user. Decide this before building any shared hosting.

## Costs: what drives them, measured where possible

No dollar figures here. None are measured, and the repo's own model is "uncalibrated and not release authority"
(`docs/company-os/COST_MODEL.md:3`).

| Driver | Per user | Measured so far |
|---|---|---|
| Claude tokens, research and post-mortem runs | 1-2 runs a day, plus one per closed call | Not yet; no real research run has happened. Measure the first run before scheduling any |
| Collector API and RPC calls | One collector per instance in Phase A | The public Robinhood Chain RPC is rate-limited and test-grade (Arb Radar README); a paid RPC is needed at scale |
| Journal storage | One SQLite file plus 14 snapshots | About 8.7 MB after the September forward test (17,635 observations), so snapshots are about 120 MB at most |
| Sandbox minutes | None in Phase A | n/a |
| Hosting (Phase B) | ECS/Fargate, RDS, S3, per `docs/company-os/AWS_DEPLOYMENT_ARCHITECTURE.md` | That document is a "preparation contract only"; nothing is deployed |

## Decisions for the owner

1. Counsel: can we send ideas to others, in which jurisdictions, and as what (tool, newsletter, advice)?
2. Phase A packaging: each user runs it on their own Mac, or we run one small VM per user?
3. Spend cap: what per-user daily limit before the scheduler goes on? The cap must exist in `desk.mjs` first.
4. Phase B timing: only after TM-03, TM-08 and TM-20 close. Do you want those prioritized?

## Next build steps (none started)

1. A per-run and per-day spend cap in `desk.mjs`, from the token usage of the first real research run.
2. A launchd schedule for `./desk research` and `./desk postmortem`, off by default.
3. A packaged per-user install (`./desk setup` already lists what is missing).
4. A shared-collector design with global observation ids, for Phase B.
