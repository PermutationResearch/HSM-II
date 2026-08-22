---
name: install-anti-rust-slop
description: Install, migrate, or tune a vendored anti-rust-slop evidence policy in a Rust/Cargo repository. Use when a user asks to add anti-rust-slop, enforce evidence-backed Rust quality gates, configure conservative rustfmt/rustc/Clippy/test/rustdoc checks, or review an existing anti-rust-slop setup without replacing repository-specific MSRV, feature, target, wrapper, generated-code, or lint policy.
---

# Install anti-rust-slop

Install the bundled stable Rust runner into the current repository and adapt it to the repository's real build contract. Keep hard tool evidence separate from contextual design review.

## Procedure

1. Read the nearest agent instructions and inspect the dirty tree. Preserve unrelated work.
2. Discover the Cargo workspace and its exclusions, `rust-version` or toolchain pin, repository Cargo wrapper, supported targets and feature combinations, CI commands, `[workspace.lints]`, `clippy.toml`, rustfmt configuration, generated/vendor paths, and intentionally unsafe/FFI crates.
3. Run a dry install from the target repository:

   ```bash
   node <skill-directory>/scripts/install.mjs --dry-run
   ```

   Pass a repository-relative destination only when `tools/anti-rust-slop` conflicts with an established tooling layout. Never target a path outside the repository.
4. Run the installer. It is idempotent when the destination matches the bundled assets and refuses a divergent destination. If a copy exists, review its diff and migrate deliberately; do not overwrite it blindly.
5. Start with a read-only baseline:

   ```bash
   cargo run --manifest-path tools/anti-rust-slop/Cargo.toml -- \
     check --manifest-path Cargo.toml --profile fast --dry-run
   ```

   Use the repository's Cargo wrapper or environment when required. Do not assume `--all-features` is valid.
6. Run `fast`, then `local`, and only then `ci` where their declared target/feature scope is supported. `ci` denies warnings from the target repository's configured Clippy policy. Adopt additional named lints in that repository only after verifying them against its pinned toolchain and existing baseline.
7. Merge target-repository lint configuration only after review. Never enable all of Clippy's `restriction`, `pedantic`, `nursery`, or `cargo` groups. Preserve existing thresholds and test allowances. Prefer narrow `#[expect(lint, reason = "...")]` for intentional findings; do not add broad `allow` attributes merely to make the runner green.
8. Treat clone/ownership, error erasure, abstraction, lock, mock, complexity, and dependency observations as review signals unless the repository has adopted a semantic rule with fixtures and a measured false-positive bar.
9. Report the copied path, toolchain, exact commands, packages/targets/features, passes, failures, warnings, not-run/skipped checks, baseline findings, and justified exceptions. Never characterize a failed or unrun check as passed.

## Migration rules

- Preserve an existing local policy as authoritative until its differences are reviewed.
- Baseline legacy findings and ratchet changed owned code; do not require a mass cleanup to install the tool.
- Keep production, test/example, public-library, generated/vendor, and unsafe/FFI profiles distinct where the repository needs them.
- Keep repository-specific rules outside the reusable runner when they encode local architecture or vocabulary.
- Retain the bundled MIT license when copying or redistributing the runner.
