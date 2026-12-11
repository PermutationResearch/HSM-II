# Native Spotifast queue control

This integration needs the local extension in `spotifast-control.patch` and the
small playback-library queue-event patch delivered alongside it. It is
based on the upstream **v0.13.2** tag, and keeps the existing app settings,
authentication code, selected skin and default MilkDrop feature. It adds no service,
new dependency or new setting. The existing pinned playback dependency is
copied and explicitly patched for this build; shared Cargo sources and the
original source checkouts are left alone.

The extension adds two commands to the existing private single-instance channel:

```sh
Spotifast queue --raw
Spotifast queue-play VERSION INDEX URI TOKEN
```

`INDEX` is one-based. `VERSION` comes from the queue reply, `URI` names that exact
track or episode, and `TOKEN` identifies the request (1–64 letters, digits, `-`
or `_`). Spotifast validates all four on its UI thread before selecting anything.
The JSON reply contains `available`, `selectable`, `version`, `current_uri`,
`context_uri`, `source`, `rows`, an optional `message`, and the latest `selection` result.
Each row contains `uri`, `title`, `artist` and `duration` in seconds. Selection
results carry `token`, `uri`, `status` (`pending`, `confirmed`, `error`) and an
optional `error` explanation.

`source` identifies `local_engine`, `remote_api` or `saved_resume`. Local playback
uses the actual engine's upcoming order. Remote playback uses the accepted Web
API queue. Before playback starts, the native saved-resume action can load the
shown saved rows at the selected occurrence. Tern rejects older bridges that
do not identify their queue source.

Remote reads request a refresh through the native queue pipeline at most once
every five seconds. Local engine queue events update the local order. The
version changes with the current song, context and queue
order, including repeated occurrences, rather than playback position. The
reply fits the channel's 16 KiB limit by exposing a contiguous row prefix.

Local song details come from one bounded batch over the existing matching-account
playback session, independently of the Web catalog's rate limit. The request
contains at most 100 supported song/episode IDs; returned identities are
validated before caching. Queue changes cannot multiply in-flight batches or
accept a stale completion. Explicitly unavailable details preserve the already
resolved prefix and expose a refresh/choose-playlist message in Tern. Missing
details never remove an occurrence or shift later song indices.

The app performs the choice one confirmed native queue-head operation at a time.
Local confirmation uses the actual URI and engine track sequence; requested-song
previews do not establish playback. Remote repeats need an observed position
before a later reset. Paused playback resumes. Errors, competing playback
commands, device changes and time limits stop the operation. Tern polls its
request result and never translates a row number into a burst of `next` commands.

Matching the current URI does not prove that the Web API and local engine agree
on the upcoming order. The first installed-app probe exposed this mismatch
after the original 17 focused native tests passed. Verification must exercise
engine/Web disagreement and actual installed playback. A `stopped` native reply
is a connected idle app, so playlist and saved-resume choices remain available.

## Rebuild

Use Python 3.12 or newer and local Git repositories containing the exact pinned
commits. The helper archives immutable commits into a **new** build root; it
does not modify either checkout or the shared Cargo Git cache:

```sh
python3 -B integrations/tern-spotifast/rebuild-native.py \
  --spotifast-repo /path/to/spotifast-repo \
  --librespot-repo /path/to/librespot-repo \
  --build-root /path/to/new-queue-build \
  --target-dir /path/to/dedicated-build-cache \
  --cargo-wrapper /path/to/hsm-repo/scripts/cargo-reliable.sh \
  --profile test --toolchain 1.99.0
```

Spotifast is pinned to `2c0f5459896f3288b30636388bea68b02489a136`
(v0.13.2), and librespot to `4118319a671f13cb3d85c7a870048216e75ee86e`.
The tiny librespot patch emits `SetQueue` from `SpircTask::notify`, including
Next, Previous and shuffle updates. The app enables these events and joins
their ordered URIs to existing metadata. Structural delimiters are removed;
duplicate playable occurrences remain.

The helper applies both patches with zero fuzz and writes a scratch-only Cargo
config overriding the seven used librespot packages under `[patch.crates-io]`.
Their versions and dependencies remain pinned; only their Git source identity
is replaced by the explicitly patched local copy. Every unrelated lock record
is preserved. `upstream.Cargo.lock` and `build-recipe.json` retain provenance,
hashes, configuration, environment and the exact build command. Existing build
roots are refused. `--prepare-only` prepares sources without compiling;
`--offline` requires all other dependencies to be cached already.

The source tag pins Rust 1.98.0. The installed candidate, its 27 queue tests and
strict Clippy check used the host's Rust 1.99.0: the guarded wrapper initially
selected the host toolchain. The helper now selects the source pin explicitly
by default. The command above overrides it to reproduce the compiler used for
this local verification; it records both selected and pinned versions.

Default features include MilkDrop and remain enabled. The local install uses
the `test` profile: the app is unoptimized and
upstream dependency optimizations are retained. The existing `tokio/test-util`
feature matches the test dependency graph and avoids a redundant rebuild.
For an optimized build, choose `--profile release`; the executable is then
`TARGET_DIR/release/spotifast`, instead of `TARGET_DIR/debug/spotifast`.
The helper builds the executable and does not install it. Keep enough free
space in the dedicated target and follow the source repository's checks.

Native regression tests include `src/control_queue.rs`, `src/player.rs`,
`src/single_instance.rs` and the `control_queue` tests in `src/app.rs`.
The Tern tests use a fake native
channel and do not access credentials or change real playback. Installed-app
verification is a separate step; a fixture alone cannot prove this integration.

## Local install and rollback

Keep a complete copy of the original `Spotifast.app` before changing it. The
local install uses Tern's plugin data directory for that backup:

```text
~/Library/Application Support/Tern/plugin-data/spotifast/rollback/Spotifast.app
```

Quit the app before replacing its executable, keep its bundle identifier, and
sign and verify the resulting bundle with the same ad-hoc signing style as the
original installation. Start it normally, then verify `queue --raw` and a real
Tern song selection. Settings and credentials are not copied, edited or cleared.

Ad-hoc builds have different macOS code identities. If the app shows a Keychain
permission prompt or its Spotify sign-in screen, complete that interaction in
the native app before testing playback. A valid `stopped` control reply alone
does not establish a signed-in playback session.

To roll back, quit the patched app and restore the backed-up complete bundle.
An upstream app update can replace the local extension. Tern detects missing
queue commands and displays an update message; it does not fall back to stale
session rows or unsafe index-based skips.

## Verification record — 2026-10-18

- Tern: 36 isolated integration tests passed; three focused resume/live tests
  passed again after clarifying the saved-queue label. Ten playlist helper
  tests passed. Stopped-state and old-bridge regressions were observed failing
  before their fixes. A new partial-metadata message regression failed on the
  old footer, then passed with two neighboring queue tests after the footer
  fix (three tests in 18.148 seconds). The suite now contains 37 tests; the full
  37-test run was not repeated. An initial focused attempt could not reach its
  assertions because Tern's renderer-ready check timed out during native
  compilation; the quiet-window rerun established the actual regression.
- Native: 27 focused queue tests passed, including engine/Web disagreement,
  duplicate event ordering, exact occurrence versions, unknown metadata,
  remote command acknowledgements and queue tails. The cold-metadata regression
  failed without the session batch, then passed with the fix. The first red
  compile was aborted by the unchanged low-disk guard before any test ran;
  retrying with one Cargo job established the regression. The default-feature
  executable built with MilkDrop. Strict default-project Clippy passed with
  `--all-targets -- -D warnings`; formatter checks passed on both Rust 1.99.0
  and the source-pinned 1.98.0. Dependency-source and review-evidence checks
  passed. Shared-tree doctor reported zero fatal conditions and zero warnings.
  Final metadata Clippy initially found two test-only `cloned_ref_to_slice_refs`
  issues; replacing those equivalent assertion allocations made the unchanged
  strict check pass (2 minutes 41 seconds). Production source and the linked
  binary were unchanged. The 27 behavioral tests ran before that test-only
  cleanup; Clippy typechecked the corrected tests without another execution.
- Rebuild helper: both patches applied with zero fuzz; pinned and explicit
  compiler override preparation passed, as did locked offline metadata
  resolution, existing-build-root refusal, Ruff and Black checks.
- Local hooks passed: merge conflicts, case conflicts, large files, Ruff and
  staged-diff Gitleaks. YAML, TOML, JSON, ShellCheck, rustfmt and Console oxlint
  hooks were skipped for this scoped file list. Gitleaks inspected the staged
  diff; no files were staged. The post-edit red-squigglies check passed.
- Installed app: the complete original bundle was backed up; the installed
  candidate's ad-hoc signature and executable hash were verified. The first
  bridge's real fifth-row test failed and led to the engine-authority fix.
  After account sign-in and separate local playback authorization, the corrected
  build passed real row-five and row-one selections through Tern. Both checks
  verified the exact playing URI, preserved playlist context and refreshed
  following row. This first successful run used metadata populated by opening
  Discover Weekly in the native app; a fresh playlist started only inside Tern
  exposed a further metadata-loading issue under the shared Web API rate limit.
  The metadata revision is now installed and its signature/hash verified; its
  fresh-playlist live test is pending renewed account consent. The new local
  build showed the sign-in screen again. The shared consent page identifies
  `ncspot` and includes account/activity reads, playback control, playlist/library/
  follow editing and image uploads. Authentication source and scopes are
  unchanged; the reason restoration failed has not been established. This
  broader consent was left for the user, separately from the prior streaming
  grant. Credentials were not read, copied, cleared or edited by the integration.

Earlier broad native library runs, before the final engine fix, were **not fully
green**: 1,184 passed / 4 failed / 1 ignored, then 1,185 passed / 3 failed /
1 ignored at one test thread. The first four failures each passed separately.
Their fixture sources and dependency versions match v0.13.2. The failures were:

- `partner_retry_after_survives_refresh_and_is_separate_from_shared_cooldown`:
  network error sending a request to a loopback fixture.
- `proxy_authentication_preserves_opaque_credentials`: fixture proxy
  `ConnectionRefused`.
- `presave_writes_are_not_replayed_after_failure_or_redirect`: empty socket read.
- `receiver_probes_bypass_an_environment_proxy`: unexpected fixture proxy
  connection.
- The serial run also failed `partner_slow_request_does_not_hold_other_callers`
  and `queue_batch_preserves_order_and_duplicates_and_stops_on_failure` in the
  existing timing/loopback fixtures; these two were not rerun individually.

Packaging ran four tests with five errors: three Arch payload cases failed
because BSD `install` could not create GNU-style `INS@…` temporary files (exit
71), and two manifest checks failed because system Ruby's Psych lacks
`safe_load_file`. Packaging files were unchanged. Initial Clippy inherited the
host's unrelated nesting thresholds and failed; the unchanged strict command
passed with Spotifast's default configuration isolated correctly. The broken
`rust-objcopy`/`libLLVM.dylib` debug-stripping warning was nonfatal.

The final full native suite, all-feature suites, doc/Jekyll builds and
Linux/Windows/Nix/Flatpak runtime checks were not rerun. The ignored native
Keychain round-trip test was not run; ordinary native tests used a fake store.
