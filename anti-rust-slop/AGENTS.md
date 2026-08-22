# Repository guidance

- `src/` and `policy.toml` are canonical. The installer skill's asset copy must match them.
- Keep the runner on stable Rust and avoid `rustc_private` or nightly-only implementation dependencies.
- Never label an unrun, skipped, timed-out, or failed check as passed.
- Do not enable Clippy's complete `restriction`, `pedantic`, `nursery`, or `cargo` groups in target repositories. Adopt named lints with evidence and scoped exceptions.
- Add focused tests for command construction, failure propagation, dry runs, installer preservation, and asset synchronization.
- Run `cargo fmt --all -- --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test --all-targets`, `node --test tests/installer.test.mjs`, `node scripts/sync-skill-assets.mjs --check`, and `node scripts/validate-skill.mjs` before release.
