# Current-build native verification

Do not run Cargo until root confirms production build session 31518 has finished.
Root owns the direct target `/private/tmp/zeron-repair-01a13466-app`.
No checks below have been executed by this planning artifact.

## Build identity and native interaction

The desktop executable built by package `company-os-desktop` is
`/private/tmp/zeron-repair-01a13466-app/debug/company-os-desktop`.
Confirm the launched process uses that executable or the new bundle copied from
it; a successful test in the Oct 9 installed 0.2.100 app cannot verify this build.
Do not clear the data directory or alter credentials to exercise an error.

Default macOS shortcuts (custom user keymap may override New session):

- Cmd+N: New session.
- Cmd+K: command palette; select “New chat” if Cmd+N is rebound.
- Cmd+/: model picker. Confirm the intended governed provider/model before sending.
- Sending follows the user's ComposerSendBehavior. Use the visible send button
  instead of assuming Enter behavior.

Use a separate QA chat. Observe loading and response without clicking the window
after send. Keep the UI idle, as the user already authorized.

## SVG smoke prompt

Paste the following prompt as a user message. Its no-tools restriction applies
to the app's model performing this synthetic visual task.

> Desktop visual QA. Do not use tools, run commands, access files, or modify
> anything. Reply only with one fenced svg block containing exactly this SVG:

```svg
<svg xmlns="http://www.w3.org/2000/svg" width="600" height="180" viewBox="0 0 600 180">
<rect x="20" y="30" width="150" height="100" fill="red"/>
<rect x="200" y="30" width="150" height="100" fill="green"/>
<rect x="380" y="30" width="150" height="100" fill="blue"/>
<text x="20" y="165" fill="white">ZERON_SVG_QA_20261013_REPAIRED</text>
</svg>
```

Capture native UI while the assistant is streaming and again after completion.
The expected preview is red, then red+green, then red+green+blue as complete
top-level children arrive, followed by the label. A model can emit this short
answer faster than screenshots; if no partial frame is captured, report only
completed preview verified. Parser component tests alone cannot certify native
incremental paint. A longer follow-up can request 120 individual top-level rect
children to increase the observable stream duration, without tools or files.

Check the SVG toolbar's Source→Preview toggle, Full view→Exit full view, and
Save preview only if export is part of the intended check. Reopen the QA chat
and confirm the completed preview remains visible. Record actual assistant
transcript, final status, generated fence, and absence/presence of error parts.

## Interactive OpenUI smoke prompt

> Desktop visual QA. Do not use tools, run commands, access files, or modify
> anything. Reply only with one fenced openui block containing exactly this:

```openui
root = Stack([FormulaTool("ZERON_OPENUI_QA_20261013_REPAIRED", [{id:"total",label:"Bill",initial:80,min:0,max:500,step:1},{id:"people",label:"People",initial:4,min:1,max:20,step:1}], [{label:"Per person",tokens:["@total","@people","/"],format:"currency"}], "Illustrative amounts in USD")])
```

Confirm an actual native visual appears, initially showing $20.00. Change People
to 8 and confirm $10.00; change Bill to 120 and confirm $15.00. Source/Preview and
Full view/Exit full view must preserve functioning controls. This preview tests
local interactive state, not durable form submission or a governed write action;
OpenUIHost only enables submission for a settled durable surface with surface_id.
Do not claim state survives reopening unless observed; reload persistence is not
implied by this preview fixture.

The repository's broader fixture is
`integrations/company-os-openui/fixtures/interactive.openui`, covering route
selection and spatial yaw/pitch as well as arithmetic.

## Stored authorization-error visibility

Open existing QA chat `2fe00f0e-1f25-4195-ad8e-3d97c4a932b5` in the new build.
Its stored HTTP 401 error should immediately render:

> Chat authorization could not refresh. Reconnect to Company OS, check that you
> still have access to this company, then retry your message.

The raw diagnostic must remain in authenticated transcript RPC output. Do not
revoke or replace credentials to fabricate this test. Replaying this stored error
proves the native chip projection/paint; it does not prove delivery of a newly
arriving failed turn. The GPUI observer regression below covers that publication
path without manual sync, navigation, or refresh.

## Exact Cargo checks, only after root releases the build

Run from `/Users/cno/hyper-stigmergic-morphogenesisII/external/company-os-desktop`.
Keep the system TMPDIR inherited; do not redirect it to the external build cache.
Repeat this env prefix on each command:

```sh
env CARGO_TARGET_DIR=/private/tmp/zeron-repair-01a13466-app CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 RUSTC_WRAPPER= RUSTC_WORKSPACE_WRAPPER= RUSTUP_TOOLCHAIN=1.97.0 RUSTUP_AUTO_INSTALL=0 cargo test -p zeron-ui --lib admission_401_error_row -- --nocapture
env CARGO_TARGET_DIR=/private/tmp/zeron-repair-01a13466-app CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 RUSTC_WRAPPER= RUSTC_WORKSPACE_WRAPPER= RUSTUP_TOOLCHAIN=1.97.0 RUSTUP_AUTO_INSTALL=0 cargo test -p zeron-ui --lib terminal_error_reaches_transcript -- --nocapture
env CARGO_TARGET_DIR=/private/tmp/zeron-repair-01a13466-app CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 RUSTC_WRAPPER= RUSTC_WORKSPACE_WRAPPER= RUSTUP_TOOLCHAIN=1.97.0 RUSTUP_AUTO_INSTALL=0 cargo test -p zeron-ui --lib unrelated_error_row -- --nocapture
env CARGO_TARGET_DIR=/private/tmp/zeron-repair-01a13466-app CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 RUSTC_WRAPPER= RUSTC_WORKSPACE_WRAPPER= RUSTUP_TOOLCHAIN=1.97.0 RUSTUP_AUTO_INSTALL=0 cargo test -p zeron-harness --lib company_auth:: -- --nocapture
```

For the new fallback regression, prove red by temporarily removing only the
HTTP401 branch in actionable_error_message after the production build completes,
run admission_401_error_row to failure, restore the exact branch, then run green.
Coordinate this temporary edit with root; do not mutate during an app build.

Full deterministic UI and harness checks (slower; execute sequentially):

```sh
env CARGO_TARGET_DIR=/private/tmp/zeron-repair-01a13466-app CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 RUSTC_WRAPPER= RUSTC_WORKSPACE_WRAPPER= RUSTUP_TOOLCHAIN=1.97.0 RUSTUP_AUTO_INSTALL=0 cargo test -p zeron-ui --lib -- --test-threads=1
env CARGO_TARGET_DIR=/private/tmp/zeron-repair-01a13466-app CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 RUSTC_WRAPPER= RUSTC_WORKSPACE_WRAPPER= RUSTUP_TOOLCHAIN=1.97.0 RUSTUP_AUTO_INSTALL=0 cargo test -p zeron-harness --all-targets --features native-fixture,installer-fixture -- --test-threads=1
```

Do not add --ignored: live paid/provider/network/install tests remain skipped and
must be reported as skipped. macOS skips Linux-only native geometry tests.
Loopback tests need the same local-network permission as earlier harness checks.

Component checks can use narrower UI filters `svg_fence::tests::`,
`openui_visualization::tests::`, and `html_visualization::tests::`. The full UI
command already includes them; don't repeat after it passes without a reason.
The existing host-web tests run with `npm --prefix integrations/company-os-openui
test`; they verify validation/rendering logic, not actual WKWebView operation.

## Evidence limits

`terminal_error_reaches_transcript_without_user_interaction` verifies the
AppState notification publishes an ErrorChip and updates virtual-list item count.
`admission_401_error_row_explains_recovery_and_preserves_diagnostics` verifies the
observable row projection and unchanged stored raw part. Neither asserts pixels
painted in a macOS window. No source repaint patch is currently evidence-backed.
Native post-send and final screenshots are required to close that original gap.
