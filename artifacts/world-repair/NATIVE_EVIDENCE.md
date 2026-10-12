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
- Full native application compilation: **passed**, exit 0, pinned Rust 1.97.0,
  `build --locked --offline -p company-os-desktop`, 21m 36s. Used the repository
  machine build queue, dedicated target, and unchanged 1.5 GiB disk guard.
  Warnings: engine 1, UI 39, desktop binary 3 (unused/dead code and deprecated
  update API); these warnings were not suppressed.
- **Actual native UI smoke passed** against a synthetic loopback API:
  - World rendered `invoice-total`, `Accepted; verification required`, and two
    occurrences, with Bead/task/candidate/verification/run lineage visible.
  - Review, verify, retry, and intended-rejection controls were visible.
  - Clicking retry with an empty reason displayed
    `Enter a reason before reviewing or retrying a repair`; no request was sent.
  - Clicking verify sent exactly one POST to the selected episode's canonical
    `/world/repairs/{episode_id}/verification` route. The fixture refused it with
    403; the UI visibly displayed the refusal and retained accepted status.
  - The owned app quit normally (exit 0); its fixture was stopped and joined.
    Fixture and IPC ports had no remaining listeners. No production mutation,
    real verification, provider call, or successful human review was performed.

The launcher used fresh profile/auth/code/target directories, explicit environment,
`ZERON_OPEN_ROUTE=world`, loopback port 3069, and synthetic company/episode IDs.
Existing profiles and credentials were preserved. The standalone executable
launched and fetched fixture data, but CUA could not select its process separately
from the installed app. Only that test process was stopped. A clone of the same
binary was placed in `/private/tmp/World Repair Smoke.app`, with a unique bundle
identifier, and relaunched with a second fresh profile and IPC port 27871.
The CUA accessibility tree and screenshots established the visible outcomes above.

Smoke logs/profile: `/private/tmp/world-repair-native-smoke-run.CHCYXY`.
Fixture/launcher: `/private/tmp/world-repair-native-smoke-recipe`.
An initial log assertion incorrectly expected `/verify`; it failed, was corrected
to the canonical `/verification` route, and passed without any application change.

The seam harness used stable Rust 1.99.0 and excludes/stubs transport/sanitizer;
those checks do not substitute for the full native build. The full build uses
`/private/tmp/world-repair-native-build/native/company-os`; all four changed
source files match the committed native files byte for byte. A narrow parent
workspace dependency link resolves the Company OS run-capability crate.

Earlier offline metadata lacked `accesskit_atspi_common v0.18.1`. Locked macOS
(aarch64-apple-darwin) dependencies were subsequently fetched successfully with
Rust 1.97.0. Two owned queued full builds were stopped before compilation to
prioritize backend proof and release its generated cache; neither was a passing
build. The final build passed; log:
`/private/tmp/world-repair-native-build-final.log`.
