# Plan 005: Make CI Prove the Whole Rust and Console Workspace

> **Executor instructions**: Follow this plan step by step. Run every verification command and confirm the expected result before moving to the next step. If anything in the "STOP conditions" section occurs, stop and report — do not improvise. When done, update the status row for this plan in `plans/README.md` unless a reviewer told you they maintain the index.
>
> **Drift check (run first)**: `git diff --stat bb136aaa..HEAD -- Cargo.toml Cargo.lock .github/workflows/ci-cognitive-infra.yml .github/workflows/company-os.yml scripts/check-committed-tree-compiles.sh scripts/company-os-infra-contracts.sh web/company-console-desktop/package.json web/company-console-desktop/package-lock.json`
> If any in-scope file changed since this plan was written, compare the "Current state" excerpts against the live code before proceeding; on a mismatch, stop and report.

## Status

- **Priority**: P1
- **Effort**: M
- **Risk**: MED
- **Depends on**: none
- **Category**: tests
- **Planned at**: commit `bb136aaa`, 2026-08-11

## Why this matters

The repository is a Rust workspace plus a Next console and an Electron desktop shell, but important CI gates validate only the root Rust package and the web console. A change in a reusable `crates/*` package, `native/company_os_native`, or the desktop TypeScript can therefore merge without the canonical Company OS workflow proving it compiles. Making the workspace and desktop boundaries explicit gives later architecture work a trustworthy, repeatable feedback loop.

## Current state

- `Cargo.toml:8-29` declares the workspace members, including `crates/company-os-api`, the `hsm-agent-*` crates, `crates/hsm-api-contract`, `native/company_os_native`, and `research/hsm-research`.
- `.github/workflows/ci-cognitive-infra.yml:24-35` runs `cargo clippy --lib --bins`, and `:85-87` runs only `cargo test --lib`; neither command names `--workspace`.
- `.github/workflows/company-os.yml:141-149` runs one root integration test (`-p hyper-stigmergy --test company_os_routes`) and the Company Console typecheck/tests. It does not compile the native workspace member or the desktop shell.
- `.github/workflows/company-os.yml:7-36` and `:38-67` include `src/company_os/**` and `web/company-console/**`, but omit `crates/**`, `native/**`, and `web/company-console-desktop/**` from both path-filter blocks.
- `scripts/check-committed-tree-compiles.sh:93-99` extracts a clean commit and runs `cargo check --lib --quiet`, so its “committed tree compiles” claim is root-library-only.
- `web/company-console-desktop/package.json:7-14` exposes a dependency-free compile gate as `npm run compile`; its lockfile is `web/company-console-desktop/package-lock.json`.
- Existing repo conventions use `bash scripts/cargo-reliable.sh <cargo args>` for Rust checks, `npm ci` for lockfile installs, `npx tsc -p web/company-console/tsconfig.json --noEmit` for the console, and `node scripts/shared-tree-doctor.mjs` before expensive shared-tree checks.

## Commands you will need

| Purpose | Command | Expected on success |
|---|---|---|
| Workspace metadata | `cargo metadata --no-deps --format-version 1` | exit 0 and lists every declared workspace member |
| Rust workspace compile | `bash scripts/cargo-reliable.sh check --workspace --all-targets --locked` | exit 0; no package or target is omitted |
| Native package compile | `bash scripts/cargo-reliable.sh check -p company_os_native --all-targets --locked` | exit 0 |
| Console typecheck | `npx tsc -p web/company-console/tsconfig.json --noEmit` | exit 0, no TypeScript errors |
| Desktop typecheck | `npm --prefix web/company-console-desktop ci` then `npm --prefix web/company-console-desktop run compile` | `tsc` exits 0 |
| Static CI contracts | `bash scripts/company-os-infra-contracts.sh` and the focused contract test named in Step 3 | both exit 0 |
| Shared-tree preflight | `node scripts/shared-tree-doctor.mjs` | zero fatal findings; warnings must be reported, not hidden |

## Scope

**In scope**:

- `.github/workflows/ci-cognitive-infra.yml`
- `.github/workflows/company-os.yml`
- `scripts/check-committed-tree-compiles.sh`
- `scripts/company-os-infra-contracts.sh` or a narrowly scoped new CI contract test under `scripts/`
- `web/company-console-desktop` CI invocation and its existing lockfile (do not change dependencies unless the compile gate proves the lockfile is invalid)

**Out of scope**:

- Changing Rust package source, workspace membership, feature defaults, or dependency versions.
- Running provider/network smoke tests as a prerequisite for the deterministic workspace compile gate.
- Replacing the existing root `cargo test --lib` behavioral lane; retain it while adding workspace coverage.
- Broad CI redesign, runner changes, or unrelated workflow cleanup.

## Steps

### Step 1: Add explicit workspace and native compile coverage

Add a deterministic Rust workspace job or step to the cognitive/Company OS CI path. It must run `cargo check --workspace --all-targets --locked` through the repository’s `scripts/cargo-reliable.sh` helper, and it must name `company_os_native` explicitly in either the command or a separate step so a future workspace-member edit cannot silently disappear from the gate. Keep the existing root library test lane because it exercises behavior that `cargo check` does not.

Use the current toolchain/cache setup in `.github/workflows/ci-cognitive-infra.yml` and `.github/workflows/company-os.yml`; do not introduce a second package manager or an unpinned toolchain. If `--all-targets` exposes a target that requires an unavailable optional feature, split that target into a clearly labeled feature-gated job and document why it is not part of the default workspace gate.

**Verify**: `bash scripts/cargo-reliable.sh check --workspace --all-targets --locked` → exit 0 locally, or report the exact environment blocker; the workflow YAML must contain an explicit workspace command and the native package check.

### Step 2: Extend the committed-tree proof and path filters

Change `scripts/check-committed-tree-compiles.sh` so the extracted clean tree checks the workspace (including all targets) rather than only the root library. Preserve its isolated temporary target directory and syntax-first behavior. Update its comments and any documentation that currently describes the check as root-only.

Add these path-filter families to both `push.paths` and `pull_request.paths` in `.github/workflows/company-os.yml`: `Cargo.toml`, `Cargo.lock`, `crates/**`, `native/**`, and `web/company-console-desktop/**`. Include the existing root Rust source/config families that the workflow is meant to gate if they are currently missing; do not remove an existing security or migration trigger.

**Verify**: `bash scripts/check-committed-tree-compiles.sh HEAD` → the extracted tree reaches a workspace check and reports success; `git diff --check` → no whitespace errors; a YAML parse/lint check used by the repository → no syntax errors.

### Step 3: Add the desktop compile gate and drift contracts

In the Company OS workflow, add a lockfile-backed desktop step that runs `npm ci` in `web/company-console-desktop` followed by `npm run compile`. Keep it separate from packaging/electron-builder; the gate must work on a headless Linux runner and must not require a GUI or macOS signing credentials.

Add a small static contract test or extend `scripts/company-os-infra-contracts.sh` to fail if:

- the canonical workflow loses `--workspace` coverage;
- `crates/**`, `native/**`, or `web/company-console-desktop/**` disappears from either path-filter block; or
- the desktop compile step no longer uses the checked-in desktop lockfile.

Model the test after existing static contracts such as `scripts/shared-tree-doctor.test.mjs`; assert the durable contract rather than a fragile line number.

**Verify**: `node --test <the new or updated CI contract test>` and `bash scripts/company-os-infra-contracts.sh` → all assertions pass.

### Step 4: Run the combined local gate and inspect scope

Run the Rust workspace/native checks, console typecheck, desktop compile, shared-tree doctor, and focused static contracts. Inspect `git diff --stat` and ensure only the files listed in Scope changed.

**Verify**: every command in “Commands you will need” that is applicable to the local environment exits 0; if a check is unavailable because of shared Cargo locks, disk pressure, or missing external services, record that exact failure and do not call the plan green.

## Test plan

- Preserve the existing root `cargo test --lib` lane.
- Add workspace compile coverage for all default workspace members and all targets.
- Explicitly compile `company_os_native`.
- Compile `web/company-console-desktop` with `npm ci` and `npm run compile`.
- Add a static regression test for workspace/native/desktop CI coverage and both path-filter blocks.
- Use `scripts/check-committed-tree-compiles.sh HEAD` as the clean-tree proof, not a dirty-tree build.

## Done criteria

- [ ] CI has an explicit default workspace/all-targets Rust compile gate.
- [ ] `company_os_native` is explicitly covered.
- [ ] The committed-tree script checks the workspace rather than only the root library.
- [ ] Company OS path filters trigger for `crates/**`, `native/**`, and desktop-console changes.
- [ ] Desktop `npm ci` + `npm run compile` is a headless CI gate.
- [ ] Static contracts prevent these coverage regressions.
- [ ] All applicable local verification commands pass, with blockers reported honestly.
- [ ] No files outside Scope are modified.
- [ ] `plans/README.md` status row is updated.

## STOP conditions

Stop and report back if:

- the workspace cannot compile because a concurrent session has broken an unrelated package;
- the proposed workspace command would require enabling an optional feature or external service not documented in the current default build;
- the desktop compile requires GUI/signing/network behavior beyond `npm ci` and TypeScript compilation;
- changing path filters would remove an existing security, migration, or Company OS trigger;
- a check fails twice for unrelated environment reasons. Report the command and output instead of weakening the gate.

## Maintenance notes

Keep the workspace command aligned with `Cargo.toml` membership: adding a new default member should automatically include it, while excluded/vendor crates remain excluded by Cargo’s declared policy. Reviewers should check that `--locked` remains present and that the desktop gate is compile-only. A future feature-gated native/runtime lane should be added as a separate, labeled job rather than silently weakening the default workspace proof.
