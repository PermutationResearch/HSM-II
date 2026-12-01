# Local Checks And CI

GitHub-hosted Actions start jobs only while the account's included monthly
minutes last, and the spending limit stops them after that. Local hooks gate
every commit and push, so they must catch real defects and stay fast enough
that no one bypasses them.

## What runs on GitHub

On 2026-12-01 each push and pull request started up to 13 workflows. That day's
128 runs used about 3,000 job-minutes by 12:25 UTC. After that GitHub refused
every job: "recent account payments have failed or your spending limit needs to
be increased". Nothing was owed; the month's included minutes were gone. So
GitHub now runs on a timetable instead:

| When (UTC)                                                     | What runs, on `main`                                                                        |
| -------------------------------------------------------------- | ------------------------------------------------------------------------------------------- |
| Sundays 04:00 (Meta-Harness 03:00, supply chain Mondays 06:17) | every validation workflow except Full suite                                                 |
| Daily 06:30                                                    | Scheduled workflow health: fails if a weekly schedule stopped firing or its last run failed |
| A pull request is opened, reopened or marked ready             | Security Review, once per pull request                                                      |
| A `v*` or `hsm-agent-v*` tag                                   | the release workflows                                                                       |
| By hand, on any branch                                         | any workflow                                                                                |

Run one by hand before merging, for example:

```bash
gh workflow run full-suite.yml --ref <branch>
```

The weekly set should take about 150–250 job-minutes, going by 2026-12-01's
run times; no scheduled run has been measured yet. A Full suite run took about
140 job-minutes on a pull request, where it selects tests; a manual run tests
everything and costs more.

`scripts/ci-validation-events.test.mjs` holds this rule: no validation workflow
starts on a push, pull request or merge queue, and no schedule runs more than
once a day. The `workflow-contracts` commit hook runs it, with the action-pinning
test, whenever a workflow or local action changes. The pull-request paths inside
the workflows (60-minute budgets, test selection, the benchmark comment) stay,
so adding a trigger back is a one-line change.

## What runs when

| When         | Entry point                                                                                           | Checks                                                                                                                                                                                                                                                                       | Typical time                        |
| ------------ | ----------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------- |
| `git commit` | `.githooks/pre-commit` → `scripts/check-before-commit.sh` → `.pre-commit-config.yaml` on staged files | merge markers, case conflicts, files over 2 MB, YAML/TOML/JSON syntax, gitleaks on the staged diff, rustfmt (per file), ruff pyflakes rules, shellcheck errors, console oxlint, workflow contracts when a workflow changes                                                   | ~1–2 s warm                         |
| `git push`   | `.githooks/pre-push` → `scripts/check-before-push.sh`, once per pushed commit                         | the same hooks over every file the pushed branch changed vs `origin/main`, gitleaks over the branch's commits, an offline replay of recorded tool trajectories against `eval-packs/golden/`, `tsc --noEmit` for the console and each `services/*` package the branch touched | ~1–2 s, up to ~25 s with typechecks |
| opt-in       | `HSM_PRE_PUSH_RUST=1 git push` or `check-before-push.sh --rust`                                       | `cargo check --lib`, only if no other Rust build is running and `/` has 4 GiB free                                                                                                                                                                                           | minutes                             |

Nothing at commit time compiles Rust or rewrites files. The Clippy complexity
signal is opt-in (`HSM_RUST_COMPLEXITY_SIGNAL=1`). In a worktree it cold-built
every dependency and filled the disk.

Hooks check only the files you stage. Existing debt elsewhere (12 committed
Rust files are not rustfmt-clean, and some console files fail oxlint) blocks a
commit only when you touch that file.

## One-time setup

```bash
uv tool install pre-commit
```

```bash
brew install gitleaks
```

```bash
bash scripts/install-git-hook-dispatch.sh
```

```bash
npm --prefix web/company-console ci
```

The installer copies one dispatcher into the git common dir and points
`core.hooksPath` at it, so every worktree runs it. It runs the branch's own
`.githooks/<hook>`, except a pre-commit from before this gate: that one cold-built
Clippy, could not block, and pushed agents to `--no-verify`. On such a branch the
commit goes through with a message to merge `origin/main`. Check the install with
`bash scripts/install-git-hook-dispatch.sh --check`; `--uninstall` restores
`.githooks`.

Do not run `pre-commit install`. It refuses while `core.hooksPath` is set, and
`.githooks/pre-commit` already calls pre-commit. The first commit downloads the
hook environments into `~/.cache/pre-commit`. Later commits reuse them.

## Run the checks by hand

Before committing, on your staged files (exactly what `git commit` checks):

```bash
bash scripts/check-before-commit.sh
```

On specific files, staged or not:

```bash
bash scripts/check-before-commit.sh scripts/check-before-push.sh .pre-commit-config.yaml
```

Before pushing, everything the branch changed:

```bash
bash scripts/check-before-push.sh
```

The same, plus a Rust compile:

```bash
bash scripts/check-before-push.sh --rust
```

`git push` checks each commit it pushes, not this checkout's `HEAD`. Pushing a
branch that is not checked out here (`git push origin other-branch` from the
shared checkout) runs that branch's own checks in a temporary worktree of it,
which borrows this checkout's `node_modules` for typechecks. Before this, such a
push was judged by whatever branch the checkout had out. To check another
branch the same way by hand:

```bash
HSM_PUSH_COMMIT=other-branch bash scripts/check-before-push.sh
```

`bash scripts/hooks/pre-push.test.sh` is the regression for this.

Use `scripts/check-before-commit.sh` rather than calling pre-commit directly.
It handles two hazards of this shared checkout:

- It always passes `--files`. A bare `pre-commit run` or `--from-ref` stashes
  unstaged edits for the duration of the run, and other sessions may be
  writing those files at that moment.
- pre-commit fails any hook during which the working tree changed, printing
  "files were modified by this hook". These hooks never write files, so that
  means another session saved a file mid-run. The wrapper retries up to three
  times and reports real failures immediately.

The gitleaks hook scans the staged diff, not the files you name, so its
"Passed" on a manual run means nothing secret is staged. To scan a file itself:

```bash
gitleaks dir scripts/check-before-push.sh --redact --no-banner
```

## Fixing failures

- **rustfmt**: format only the reported file. `rustfmt path.rs` also rewrites
  every child module. The hook checks HEAD's copy: if HEAD was clean or the
  file is new it prints the one-file command; if HEAD was already unformatted
  it tells you to format only your own hunks.
- **oxlint / ruff / shellcheck**: fix the reported line. Ruff runs only
  pyflakes rules (`F`), so failures are undefined names, unused variables and
  bad imports, not style.
- **gitleaks**: remove the secret and rotate it if it was ever pushed. For a
  test fixture, use an obviously fake value or a `gitleaks:allow` comment on
  that line.
- Never use `git commit --no-verify` to get past a failure. Fix the cause, or
  report the failure and leave the commit to its owner.

## Self-hosted CI (only if local hooks are not enough)

Recommendation: one persistent, repository-level GitHub Actions runner on a
small always-on Linux box. It runs the same `scripts/check-before-push.sh
--rust` that the pre-push hook runs. Avoid this 16 GB laptop for it: CI Rust
builds would compete with interactive sessions for disk and swap.

Facts this rests on (checked 2026-10-07):

- Self-hosted runner usage is free today
  ([billing docs](https://docs.github.com/en/billing/concepts/product-billing/github-actions)).
  A $0.002/min platform charge announced for March 2026 was postponed, not
  cancelled
  ([GitHub](https://github.com/resources/insights/2026-pricing-changes-for-github-actions)).
- No official source says whether self-hosted jobs start while the account is
  under a payment block. One org reported self-hosted runners working as a
  workaround
  ([community discussion](https://github.com/orgs/community/discussions/199036)).
  Another report says a billing lock stops all dispatch. **Test with a trivial
  job before investing more.** If it does not start, fix billing; nothing else
  will start a job.

### Steps

1. On the box, create an unprivileged user (`ci`) that holds no SSH keys or
   cloud credentials. Install git, Node 24, rustup, `pre-commit`, and
   `gitleaks`.
2. In GitHub, open **Settings → Actions → Runners → New self-hosted runner**,
   choose Linux and the architecture, and run the download commands it shows
   as `ci`. The registration token expires after one hour
   ([docs](https://docs.github.com/en/actions/how-tos/manage-runners/self-hosted-runners/add-runners)).
3. Register and install it as a service
   ([docs](https://docs.github.com/en/actions/how-tos/manage-runners/self-hosted-runners/configure-the-application)):

   ```bash
   ./config.sh --unattended --url https://github.com/PermutationResearch/HSM-II --token <TOKEN> --name hsm-ci-1 --labels hsm
   ```

   ```bash
   sudo ./svc.sh install ci && sudo ./svc.sh start
   ```

4. Add `.github/workflows/local-checks.yml` only after the runner shows as
   Idle. A job that targets a missing runner sits queued:

   ```yaml
   name: local-checks
   on:
     push:
       branches: [main]
     pull_request:
   concurrency:
     group: local-checks-${{ github.ref }}
     cancel-in-progress: true
   jobs:
     checks:
       runs-on: [self-hosted, linux, hsm]
       timeout-minutes: 60
       steps:
         - uses: actions/checkout@v4
           with:
             fetch-depth: 0
         - run: npm --prefix web/company-console ci
         - run: bash scripts/check-before-push.sh --rust
   ```

### Keeping it secure and fast

- Keep the repository private. Self-hosted runners on a public repo run
  anyone's pull request
  ([security guidance](https://docs.github.com/en/actions/reference/security/secure-use)).
  Require approval for workflows from outside collaborators.
- Run as `ci`, never as an admin. Store no long-lived credentials on the box.
  Pass secrets through Actions secrets, never as command-line arguments, where
  `ps` can read them.
- The runner must update within 30 days of a release or GitHub stops queueing
  jobs to it
  ([docs](https://docs.github.com/en/actions/reference/runners/self-hosted-runners)).
  Leave auto-update on.
- A persistent (non-ephemeral) runner keeps `target/`, `~/.cargo` and the
  pre-commit cache between jobs, so do not add `actions/cache`. `concurrency`
  cancels superseded runs, and a single runner serializes Rust builds.
