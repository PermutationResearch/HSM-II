# CI performance and verification

Hosted jobs now run on PRs. The historical billing failures below do not
measure the latency of successful runs. Use the current job summaries and
timing artifacts for per-revision measurements.

## Historical baseline

The audit covers 150 runs, 1,020 jobs and first attempts only. Only 321 jobs have
complete phase timelines. Another 684 have neither runner assignment nor steps;
they cannot be counted as fast executions. Nearest-rank phase percentiles are:

| Phase                     |  p50 |   p95 | Observations |
| ------------------------- | ---: | ----: | -----------: |
| Dispatch waiting          |  2 s |  30 s |          323 |
| Setup                     | 16 s | 157 s |          321 |
| Running, gaps and cleanup |  7 s | 664 s |          321 |

Complete timelines total 996.4 job-minutes: 158.0 setup and 838.4 running.
Only two PR commit cohorts occur in the sample, and neither succeeded. There is
no defensible healthy PR median/p95. All 150 legacy usage responses report zero
billable milliseconds despite recorded executions; they do not establish the
invoice or a monthly cost baseline.

## Required behavior

- Existing validation workflows run unfiltered on main and `merge_group`.
  Branch feedback cancels superseded revisions; main and queue revisions retain
  distinct concurrency groups, including pending runs.
- `Full suite` discovers tracked package, standalone Node/Bun, Python and Rust
  workspace entrypoints. Harbor challenge verifiers are separately labeled
  scenario artifacts, with their `/app` prerequisites recorded in the inventory.
  A package test script alone is not a proof of assertion coverage.
- Every discovered full entrypoint runs on PRs too. PR selection is deliberately
  inactive until the full gate can be required externally and all non-imported
  inputs have a supported dependency model. The experimental selector refuses
  a supplied diff that omits a real Git change and otherwise falls back to full
  on unmodeled inputs. Current package/runner configuration forces that fallback.
- Cognitive PR, merge queue, feature branch and scheduled runs exercise Ollama
  and each configured vendor. The context benchmark uses configured OpenAI
  and Anthropic endpoints, or Ollama when neither is available. With no
  endpoint configured, the runner starts a pinned CPU model and verifies a
  real reply. The provider plan lists the exact live coverage in the run summary.
  Main pushes used for image promotion and manual runs require all four vendor
  keys. No selected provider can fall back to a mock or another provider.
- Tests run once. Missing selected credentials, failed installs/builds, skipped
  or empty supported test runs, and missing prerequisites fail validation.
  The final gate rejects failed, cancelled, skipped or absent dependencies.
- Ordinary suites have 30 seconds to prepare dependencies and 60 seconds
  for all setup, including service initialization. The job start timestamp
  comes from GitHub. Missing timing metadata fails the job. Test commands
  have 60 seconds on PRs and 150 seconds on main and the merge queue. Total
  running time must stay below 150 seconds within a four-minute job.
- The required Rust workspace job has a 300-minute deadline and five minutes
  for setup, because it builds the whole workspace cold. It compiles the
  locked workspace with `--no-run`, then invokes
  `bash scripts/cargo-reliable.sh test --workspace --locked -- --include-ignored`.
  The job summary reports each phase and the `timings-rust-workspace` artifact
  retains command timings.
  A timeout or any failed build, fixture or test still fails the full gate.
- The required live Console job has a 30-minute deadline, with 20 minutes for
  tests, because a local CPU model answers its live turns. It runs the entire
  Console package once with the signed worker, verified backend, Chromium
  and real local Ollama. Its job summary and `timings-live-console` artifact
  report each phase against those limits. The full gate still
  requires success from both dedicated jobs and the ordinary suite matrix.
- Linux runs the PostgreSQL, executor and local Ollama proofs. The analytics
  binary runs on fresh and replayed migrations with private PostgreSQL roles.
  The native VCS job runs the sandbox-exec cases on macOS and checks each
  named test against the harness output.
- Setup, native build and artifact verification are distinct phases. Console's
  one production build feeds both OSS packaging and the otherwise unreachable
  artifact-dependent tests. Independent test suites do not wait for that build.
- Caches contain dependencies/build outputs, never test results. Main seeds
  installed dependencies before later tests. PR/queue cache access is read-only.

Run `node scripts/ci-suite-inventory.mjs list` for the current inventory and
`node scripts/ci-prepare-suite.mjs --suite ID --plan` for exact prerequisites.
Use `node scripts/ci-budget.mjs --seconds N --label LABEL -- COMMAND ...` for
one-execution timing records; exceeding the budget kills the owned process
group and cannot return success.

## Measured tool choices

These are local measurements on macOS ARM64, not Linux CI percentiles.

| Operation                           |              Before |                Candidate | Evidence                                           |
| ----------------------------------- | ------------------: | -----------------------: | -------------------------------------------------- |
| Console cold typecheck              | TypeScript 20.942 s |              Bun 0.919 s | Same 672 project paths, no diagnostics             |
| Console warm typecheck, median of 3 |             1.417 s |                  0.195 s | Same paths and diagnostics                         |
| Console fresh install               |        npm 11.571 s |              Bun 5.726 s | Same 504 installed name/version identities         |
| OpenUI fresh install                |         npm 2.650 s |              Bun 0.384 s | Same 12 identities; both builds and 63 tests pass  |
| Formatter, median of 3              |       Oxfmt 0.093 s | Bun/Oxfmt flavor 0.052 s | Same 771 debt paths and six byte-identical outputs |
| Cloudflare package cold install     |         npm 8.755 s |             Bun 12.482 s | Same 173 identities and 109 passing workerd tests  |

Bun's Oxfmt flavor is chosen over the slower standalone formatter. Formatting
is checked on changed files; the 771 existing Console debt paths are not called
formatted. Existing custom Oxlint rules remain enforced. Enabling all five
Oxlint categories at once produced 69,514 diagnostic lines; that experiment is
not a passing lint result or permission to suppress them.

The Cloudflare package retains npm because the candidate is measurably slower
for cold installation. TypeScript remains installed where declarations or the
compiler API are used. Bun internally replaces esbuild's installer; native
transform/build probes passed, and this difference is explicitly recorded.
Other required lifecycle scripts are trusted and executed rather than blocked.

## Outstanding live validation

The new gate intentionally exposes existing debt. One direct execution of the
102 formerly unreachable Console files produced 344 passing tests, 9 failures
and 11 skips. Missing OpenUI dependencies/build artifacts explain some failures;
the unpublished desktop source dependency and stale source-contract assertions explained
others. The desktop inputs now have an exact private-fork checkout action, and the
two stale assertions were replaced with cancellation/principal behavior tests
that each fail when the corresponding real behavior is broken. Browser/live API/native-document prerequisites and platform-only tests
must run in their supported environments; they are not waived to turn CI green.

Full Rust/native compilation was not run locally: there is no existing native
addon artifact and the shared machine lacks the disk headroom for the full
workspace build. The platform resolver's five existing smoke cases passed after
removing the Node smoke driver's macOS-only `.dylib` path.

After provisioning, obtain real cold/warm runs and per-file durations on 8-core
machines before choosing duration-balanced shards or expanding shared-process
test execution. A 14-file Console experiment preserved 144 test names/results
over three randomized seeds and fell from 0.393 s to 0.167 s; this does not prove
shared-state safety for the entire repository. MCP's 360-case shared-process
experiment was slower than process isolation, so that switch is not adopted.

## Account, secret and spending decisions

1. Provision compatible external runners and configure the `CI_RUNNER_*`
   variables. Every architecture needs an equivalent runner; macOS Intel release
   checks cannot silently move to ARM. Until provisioned, hosted fallbacks remain
   active. Blacksmith lists 2-core Linux at $0.004/min; an 8-core quote and actual
   measured usage are needed for a monthly forecast. Optional sticky storage is
   $0.50/GB/month. No runner purchase or billing change has been made.
2. Enable enforceable required checks and a merge queue for the private repo.
   GitHub's API currently returns 403 for protection/rulesets. Private merge
   queues require organization ownership and Enterprise Cloud, advertised at
   $21/user/month. Repository transfer/plan changes need an owner decision.
   Require the full gate and the existing validation checks before any merge;
   main's after-merge checks alone cannot protect entry to main.
3. Supply `CI_DESKTOP_READ_TOKEN` with read-only Contents access to the private
   `PermutationResearch/company-os-desktop` fork. The built-in root-repository
   token cannot read that sibling. The exact published pin is used; dirty
   external desktop edits are never copied or published. Secret storage adds
   $0/month.
4. Supply the missing provider credentials and isolated live/browser/native
   fixtures. Adding secrets itself has no charge; provider consumption cannot
   be forecast from the skipped historical runs. Set an explicit usage cap
   before activating billable provider tests.

No reliable after-CI total or monthly before/after invoice exists yet. Report
those only from executed runs and authoritative billing data.

## Integrated local result and remaining targets

The complete pre-push script passed in **17.348 seconds**, including hooks,
formatting, secret scanning, golden replay, Console checks, five service
checkers and every touched service's package tests. Rust compilation was not
requested. This exceeds the nine-second local target; it is not a passing
performance result. The service runner preserves all 678 current case results
(657 passed, 21 existing macOS platform skips), including the new child-startup
regression. CI's stricter no-skip reporter rejects those
existing platform skips until the platform coverage is made explicit.

The integrated workflow/format/inventory/selector/typecheck contracts passed
51 tests with zero skips. The complete randomized CI-helper contract set then
passed **259 tests with zero skips** (seed917, file concurrency2). Full
actionlint passed with Shellcheck enabled. The existing pushed-ref hook
regression passed.
Current checks have not exercised every production test entrypoint, full Rust
compilation, native addon compilation, all live provider calls, or cold Linux
installs. Required checks and the merge queue have not been enabled externally.

| Requirement                             | Current evidence                                                                                                                        |
| --------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------- |
| Healthy PR p50 <120s / p95 <180s        | Unmeasured; hosted jobs never start                                                                                                     |
| Waiting <10s                            | Historical p95 30s; external routing prepared, no runner provisioned                                                                    |
| Setup <60s / PR cache hits >95%         | Raised from 30s after hosted runs measured 31-42s (2026-12-21); exact caches implemented, live hit rate unmeasured                      |
| Lint/typecheck <5s                      | Console Oxlint local 2.187s; Bun typechecks measured; parallel five-second CI budgets configured                                        |
| Every lint category enabled             | Not complete: broad candidate emits 69,514 diagnostic lines; existing rules stay enforced                                               |
| Test shards <60s / balanced full ~150s  | Budgets implemented; hardware-specific duration measurements and balancing remain outstanding                                           |
| PR diff selection                       | Conservative experiment tested, inactive until dependency model and enforced full gate are established                                  |
| Shared test isolation                   | Narrow Console experiment faster; MCP candidate slower; global switch not justified                                                     |
| Bun everywhere                          | Seven additional CI packages migrated; measured-slower Cloudflare install stays npm; large Desktop/Market installs lack disk for parity |
| Local push <9s                          | Complete integrated push check 17.348s; target not achieved                                                                             |
| Every existing job's full timing budget | New full-suite lanes enforce complete setup/running budgets; older validation/release jobs still need measured budgets                  |

### Monthly cost decision

No new account or paid capacity was purchased. A responsible before/after CI
invoice cannot be derived from zero-valued historical usage responses. Total
recorded historical execution is **996.4 job-minutes across complete timelines**;
after-CI execution and monthly cost remain unavailable.

For an explicitly illustrative capacity envelope, 10,000 eight-core Linux
job-minutes plus 2,000 two-core minutes would be about $168/month gross if the
eight-core rate is $0.016/min (linear estimate from the verified two-core
$0.004/min; confirm the interactive quote before purchase). Optional 20GB sticky
storage adds $10/month. Private merge queue licensing starts at the advertised
$21/user/month and requires organization ownership. macOS ARM starts at
$0.08/min; compatible Intel capacity needs a separate vendor quote. Live API
costs need an owner-set cap. These are planning examples, not measured savings
or this repository's forecast. Sources: [Blacksmith pricing](https://www.blacksmith.sh/pricing),
[GitHub plans](https://github.com/pricing), [private merge queue eligibility](https://docs.github.com/en/enterprise-cloud@latest/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue).

### Access diagnosis

A private-repository 404 did not mean this repository had disappeared. The
active CLI identity lacked access; an already-configured owner identity could
read the canonical repository. Verify the configured identity and read access
per process before diagnosing a missing remote. Never switch shared global
credentials or print tokens/remotes containing credentials.
