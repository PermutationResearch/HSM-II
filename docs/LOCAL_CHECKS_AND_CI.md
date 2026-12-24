# Local Checks And CI

GitHub-hosted Actions have not started a job since 2026-08-05: the org account
has a billing block. Local hooks are the only gate that runs, so they must
catch real defects and stay fast enough that no one bypasses them.

## What runs when

| When         | Entry point                                                                                           | Checks                                                                                                                                                                                                                                                                                                                                                                              | Typical time                        |
| ------------ | ----------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------- |
| `git commit` | `.githooks/pre-commit` → `scripts/check-before-commit.sh` → `.pre-commit-config.yaml` on staged files | merge markers, case conflicts, files over 2 MB, YAML/TOML/JSON syntax, gitleaks on the staged diff, rustfmt (per file), ruff pyflakes rules, shellcheck errors, console oxlint                                                                                                                                                                                                      | ~1–2 s warm                         |
| `git push`   | `.githooks/pre-push` → `scripts/check-before-push.sh`, once per pushed commit                         | the same hooks over every file the pushed branch changed vs `origin/main`, gitleaks over the branch's commits, an offline replay of recorded tool trajectories against `eval-packs/golden/`, the SHACL and failure-class mapping checks when an ontology file or a classifier changed (needs `uv`), `tsc --noEmit` for the console and each `services/*` package the branch touched | ~1–2 s, up to ~25 s with typechecks |
| opt-in       | `HSM_PRE_PUSH_RUST=1 git push` or `check-before-push.sh --rust`                                       | `cargo check --lib`, only if no other Rust build is running and `/` has 4 GiB free                                                                                                                                                                                                                                                                                                  | minutes                             |
| opt-in       | `bash scripts/check-before-push.sh --company-brain`                                                   | Rebuild the Rust API, verify an offline browser turn, then run the maintenance workflow with two MLX checkpoints and rollback                                                                                                                                                                                                                                                       | minutes                             |

Nothing at commit time compiles Rust or rewrites files. The Clippy complexity
signal is opt-in (`HSM_RUST_COMPLEXITY_SIGNAL=1`). In a worktree it cold-built
every dependency and filled the disk.

### Company OS release verification

Run the opt-in command on a Mac with `sandbox-exec`, PostgreSQL 16 and pgvector,
cached Rust dependencies, the installed console dependencies, Chromium and
Ollama. Put PostgreSQL tools on `PATH`. Set `HSM_AGENT_CHAT_MODEL` to an
installed local Ollama model, `HSM_BRAIN_PROOF_BASE` to a local Qwen2 directory,
and `HSM_COMPANY_MODEL_RELEASE_PYTHON` to an absolute Python executable with
MLX and mlx-lm 0.29.1. The check creates private PostgreSQL instances and
ignores the configured company database. The browser and MLX tests use
separate fixtures. Neither sends an order to a live contractor.

The Company OS PostgreSQL CI job runs `bash scripts/company-brain-proof.sh --contracts`
with its disposable service. This covers the linked workflow through
dataset review and tenant erasure, plus release admission tests. Linux CI
does not certify local model execution or the offline browser turn.

Hooks check only the files you stage. Existing debt elsewhere (12 committed
Rust files are not rustfmt-clean, and some console files fail oxlint) blocks a
commit only when you touch that file.

## Security review

The pre-push check and the **Security Review** workflow run the same offline
reviewer. To inspect a branch locally, run
`node scripts/security-review.mjs origin/main HEAD`. Substitute the PR base and
head refs as needed. Only committed changes since their merge base count.
Run the reviewer tests with `node --test scripts/security-review.test.mjs`.

- New private key headers and recognized API token patterns fail the check
  (exit 1). Obvious example tokens in tests or archived fixtures produce
  warnings. Missing history or an unreadable diff fails the check (exit 2).
- Warnings flag possible SQL interpolation, shell execution, dynamic code,
  unsafe HTML, disabled TLS verification, privileged PR triggers and removed
  Company OS authorization checks. Inspect the location to confirm the risk.
- The reviewer uses line patterns. It can miss multiline changes and cannot
  verify data flow. It skips generated and vendored directories, and omits
  source-code heuristics in test files and archived snapshots. Keep Gitleaks
  and the Company OS mutation authorization inventory enabled.

For same-repository PRs, GitHub shows annotations and a summary. A separate job
updates one bot comment with up to 20 findings and marks it clean after fixes.
The reviewer sends no source to a model and needs no provider credentials.

### Reviewed matches

Run `node scripts/security-review.mjs origin/main HEAD --show-reviewed` to
see each decision with its rule, location and rationale. The reviewer recognizes
React property comparisons and JavaScript SQL filters whose alternatives are
fixed clauses. Other interpolations in the same query still trigger review.

For findings that need human judgment, `scripts/security-review-evidence.json`
records the reviewed path, Git blob, rule, exact lines and reason. The reviewer
checks those against the committed head. It also checks any listed dependencies
and, for a moved authorization check, the original file at the merge base.
Blocking findings always stay visible. A change to previously reviewed code
can produce a `review-context` warning even when the original line did not change.

Recheck where values come from and which code uses them before updating an
entry. Use `git rev-parse HEAD:path/to/file` for the reviewed object ID. Keep
the reason free of source snippets and secrets. Never refresh IDs in bulk.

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
(cd web/company-console && bun install --frozen-lockfile)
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

## Research and executor tests

The research package has a separate dependency lockfile. Restore it before
running its full suite from the repository root:

```bash
npm ci --prefix web/research/core/json-runtime
node --test --test-concurrency=4 'web/research/tests/*.test.mjs'
```

For the executor, install its dependencies and use its package test command:

```bash
npm ci --prefix services/executor
npm --prefix services/executor test
```

Executor integration tests start their own kernel sandbox and local servers.
On macOS, run them from a host terminal or an approved host test runner: an outer
Codex sandbox can prevent `sandbox-exec` from starting, causing EOF or missing
protocol frames before a cell runs. Keep the executor's kernel and Node
permission controls enabled. On macOS the suite reports Linux-only cases as
skipped; verify those separately on Linux.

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
