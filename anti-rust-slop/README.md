# anti-rust-slop

`anti-rust-slop` is an evidence runner for Rust repositories and coding agents. It makes formatting, compilation, configured Clippy policy, tests, doctests, builds, and rustdoc results explicit without pretending that counts of clones, locks, traits, or `unsafe` prove bad design.

The project adapts the delivery model of [`dmmulroy/anti-slop`](https://github.com/dmmulroy/anti-slop): inspectable policy is vendored into each target repository, owned locally, and installed through an agent skill that refuses blind overwrites.

## Principles

- Native Rust tools are authoritative for hard gates.
- Contextual design smells remain review signals until a semantic detector has measured precision.
- Every result records the exact command, scope, exit status, stdout, and stderr.
- Failed, skipped, and unrun checks remain distinct from passes.
- Existing repository wrappers, features, MSRV, generated code, and lint exceptions are preserved.
- Clippy's complete `restriction`, `pedantic`, `nursery`, and `cargo` groups are never enabled blindly.

## Run from source

```bash
cargo run --manifest-path /path/to/anti-rust-slop/Cargo.toml -- \
  check --manifest-path /path/to/project/Cargo.toml --profile fast
```

Use `--format json` for machine-readable evidence, `--dry-run` to inspect commands, and `--locked` or `--no-locked` to override automatic lockfile detection.
The JSON contract is documented by [`schemas/evidence-v1.schema.json`](schemas/evidence-v1.schema.json).

Profiles in [`policy.toml`](policy.toml):

- `fast`: rustfmt and `cargo check`.
- `local`: fast checks plus the repository's configured Clippy policy and tests.
- `ci`: strict Clippy, an actual build, all-target tests, separate doctests, and rustdoc warnings.

`--all-features` is deliberately absent. Repositories with feature matrices should express and test their supported combinations explicitly rather than assuming every feature composes.

## Install with the agent skill

The skill at [`skills/install-anti-rust-slop`](skills/install-anti-rust-slop/SKILL.md) copies a synchronized source bundle to `tools/anti-rust-slop/`. The installer is idempotent for an identical copy and refuses a divergent existing destination.

```bash
node /path/to/install-anti-rust-slop/scripts/install.mjs --dry-run
node /path/to/install-anti-rust-slop/scripts/install.mjs
cargo run --manifest-path tools/anti-rust-slop/Cargo.toml -- \
  check --manifest-path Cargo.toml --profile fast
```

## Develop

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
node --test tests/installer.test.mjs
node scripts/sync-skill-assets.mjs --check
node scripts/validate-skill.mjs
python3 /path/to/skill-creator/scripts/quick_validate.py \
  skills/install-anti-rust-slop
```

The CLI is intentionally a stable Cargo subcommand/orchestrator, not a custom compiler plugin. Broadly useful missing semantic lints belong upstream in Clippy; repository-specific architecture policy belongs in the adopting repository.

Current v0.1 boundaries: command timeouts, changed-line diagnostic baselines, feature-matrix expansion, Miri, dependency audits, SemVer checks, and contextual LLM review are not yet automated. A missing executable is recorded as a failed gate; the runner never infers a pass from missing evidence.
