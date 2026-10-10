# Native desktop repair surfaces

Repository base: `89137c6e00c1e3e798ee1b16977d3c54d5801d15`.
Implementation branch: `codex/world-repair-surfaces` in `/private/tmp/world-repair-desktop`.
Local commit: `255df05e` (four owned files; working tree clean).
No native pre-commit framework or repository check wrapper was present; those hooks were skipped.
The adjacent patch preserves the four owned source changes outside the disposable checkout.
Apply it to the matching native repository with `git apply --check` followed by `git apply`.

The implementation adds allowlisted repair DTOs, paginated repair reads with explicit
partial/error status, stage and evidence labels, and human verify/retry/disposition
controls using the existing authenticated world mutation transport. It removes the
failure shortcut that directly created a repair chat.

Verification in this session:

- `rustfmt --edition=2024 --check` on all four files: passed.
- `git diff --check`: passed.
- Isolated production DTO/projection harness: four tests passed. The transport and
  sanitizer were excluded/stubbed; this is not a native application build.
- Isolated production WorldAction/request seam: one test passed for validated
  company-relative routes, UUIDs, dispositions, and required reasons.
- Removing the repair mapper in the isolated harness made the lineage regression
  fail (zero rows versus one); restoring production code passed.
- Full native application compilation: running with pinned Rust 1.97.0 and a
  dedicated target through the repository build queue and unchanged disk guard.
- Running native UI smoke: pending successful application build. The prepared
  launcher uses a fresh profile, isolated auth/code/target directories, explicit
  environment, `ZERON_OPEN_ROUTE=world`, and a loopback-only synthetic API that
  rejects all mutations. Existing profiles and credentials are preserved.

The seam harness used stable Rust 1.99.0 and excludes/stubs transport/sanitizer;
those checks do not substitute for the full native build. The full build uses
`/private/tmp/world-repair-native-build/native/company-os`; all four changed
source files match the committed native files byte for byte. A narrow parent
workspace dependency link resolves the Company OS run-capability crate.

Earlier offline metadata lacked `accesskit_atspi_common v0.18.1`. Locked macOS
(aarch64-apple-darwin) dependencies were subsequently fetched successfully with
Rust 1.97.0. Two owned queued full builds were stopped before compilation to
prioritize backend proof and release its generated cache; neither was a passing
build. The final build is compiling; log:
`/private/tmp/world-repair-native-build-final.log`.
