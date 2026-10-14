# Zeron native visual smoke — October 13, 2026

Session: `01a13466-2c08-7a82-8025-2c424321cf6a`.

**Live result: failed before model execution. Incremental SVG is not verified in the installed app.**

## Repair checkpoint — October 13, 07:20 Toronto

**Later verification update:** official internal preparation passed at
`/private/tmp/zeron-private-integration-candidate-01a13466-C2`, expected tree
`cade1450f3d228361008ae89bb129d0ae60c3a7f`. Framework status `schema_verified`:
fresh494, exact493baseline→494upgrade, and cleanup passed all12gates.
The current production harness compiled, and its real public ACP fixture passed
two-turn renewal/session/process/model identity, signed-file update, shutdown,
drain and cleanup assertions. Timer-only red/green proof is in progress. The
new Keychain/expiry/cancellation fixes are included in that successful harness
compile; their focused subprocess tests remain pending. The older50-test receipt
predates those final changes.

The actual private API build stopped at its500MiB disk floor after522s, with
no compiler error reported and no completed binary. Only our own stopped cache
and verified pre-final artifacts are being relocated to the external volume;
the same build will resume after relocation. Both initial completed binaries
were hash-archived because they predate the final paired repair. No application
runtime or native visual success is claimed by schema/ACP evidence.

The initial reproduction below remains valid. Subsequent repair work supersedes
the earlier statement that no production source was changed. No replacement app
or API runtime has been installed by this session, and no live SVG/OpenUI success
has been established.

- Desktop source now refreshes the signed task worker before admission and
  distinguishes revoked access, temporary outages, and an incompatible older
  API. It also renews the same admitted run before its grant expires, publishes
  the latest signed grant atomically to an owner-only file, preserves identity
  and immutable authorization claims, and stops when authority expires.
- Transcript source projects this specific admission 401 into a readable
  recovery message while preserving the raw stored error. An observer contract test
  covers notification of an empty streaming reply becoming a terminal error.
  The full GPUI contract test has not run; no production repaint change was made.
- Exact-source isolated auth/policy/file checks passed **50/50**. They do not
  certify the real ACP renewal loop. A public ACP fixture is prepared with the
  actual production harness and owned fake external broker; its build is blocked
  before startup, so the fixture and native error replay remain unverified.
- A private server candidate contains the scoped exchange, guarded assignment,
  OpenUI, MCP worker refresh, and forward UI-state recovery repairs. Its four
  private commits and focused red/green evidence are preserved in the checkpoint.
  Combined MCP focused tests passed **12/12**. Full candidate fresh/upgrade replay
  and actual compiled API verification have not run. The private applied
  assignment migration collides numerically with a different canonical migration;
  this candidate is a private repair, not a canonical release certification.
- The desktop app and a preliminary API executable compiled successfully in
  this session. The app needs a rebuild after the final renewal refinements, and
  the preliminary API was built from the shared source rather than the reviewed
  private candidate. Neither is ready for deployment.

### Host startup incident and recovery

New executables are stalling before `main`: two Rust build scripts and a tiny
independent C program all remained at `_dyld_start + 0`, with 32–48 KiB RSS and
no application output. The C probe was stopped after preserving its sample.
macOS `syspolicyd` simultaneously logged repeated `Unable to initialize qtn_proc:
3` and `dispatch_mig_server returned 268435459`. The underlying OS cause remains
unproven. Signature verification passed for the compiled app; no security
settings, quarantine attributes, or live executable signatures were changed.
Administrator inspection was unavailable (`sudo -n` required a password).

During the failure the internal volume had approximately 0.8 GiB available. Only owned rebuildable
artifacts were archived/offloaded; unrelated caches and work were preserved.
The external candidate preparation timed out during Git clone and remains
preserved. At approximately07:30, free space rose to3.2GiB and the exact same C
probe succeeded in14ms without a restart or settings change. The user was told
the restart was no longer needed. The cause and relationship to disk pressure
remain unproven. Official internal candidate preparation and public ACP checks
have resumed; these failures do not establish an auth or SVG implementation failure.

### Expanded UI and OptChat coverage

The saved matrix covers each offered, selectable harness/model: plain text
admission, incremental SVG, OpenUI controls, streaming lifecycle, stop/follow-up,
reopen, picker readiness and model preservation. The renderer sweep also covers
charts/Mermaid/Markdown, queue/mentions/attachments, panels, navigation/search,
projectless folders, Providers rows, usage tooltips, and company health/work
surfaces. These native checks are pending; installed CLI presence is not
authenticated harness readiness.

OptChat terminal tests passed **80/80**, including last-message merge ranking,
full rendered byte budgeting, and persisted 128K→64K batching. A production Pi
Durable fixture using a synthetic model preserved SVG through reopen, dedup,
summary follow-up, and byte accounting. Neither fixture establishes a desktop
connection or a real-provider cache-hit rate. Shared compactor tool/system
cache, four-line cache marks/write coordination, measured cache hits, and the
desktop Pi Durable/OptChat integration remain outstanding.

Saved continuation: [checkpoint-01a13466/RESUME.md](checkpoint-01a13466/RESUME.md).
The older section below describes the initial QA only.

The installed `/Users/cno/Applications/Company OS.app` identifies itself as
0.2.100; its executable is dated October 9, 2026, 15:48. Current canonical
source reports 0.2.112 and has an October 12 upstream merge. These are different
artifacts. No completed current binary was found in the installed location,
the repository target, or the inspected October 13 desktop build target.
The existing `/Volumes/HSMAuditBuildCache/desktop-chat-fix-1013/build.log`
records `WATCHDOG: root free 682576KiB < 1GiB, stopping` and `BUILD_EXIT=75`.
That build was not executed by this session. No app update was installed.

## Native reproduction and evidence

Created a separate synthetic QA chat through the native UI, requesting only a
fenced SVG with three independent red/green/blue rectangle children and a
`ZERON_SVG_QA_20261013` label. The prompt forbade tools, commands, file access,
and modifications. The app showed activity, then displayed only the prompt:
no answer and no error. The user independently captured the blank view.

Authenticated, read-only local RPC inspection (`WatchChats`,
`WatchDocMessages`, `WatchSessions`) found chat
`2fe00f0e-1f25-4195-ad8e-3d97c4a932b5` configured with harness `omp`, model
`openai-codex/gpt-5.6-sol`, and high reasoning. Its stored transcript contained
one complete user entry and one complete assistant entry containing an error:

```text
harness protocol error: Company OS run admission returned HTTP 401:
invalid, expired, revoked, inactive, or ambiguous principal token
```

There was no generated SVG or assistant text. The QA chat had no active
session in the subsequent status snapshot. A separate earlier global status
snapshot showed one working session; it did not identify that session as QA.

After reconnecting UI inspection and sending a navigation keyboard action,
the same chat visibly displayed the stored red error panel. This establishes
that the error was recoverable and renderable; it does not identify whether
delivery, invalidation, or repaint caused the earlier blank view.

The installed application also displayed an existing codebase chart, alongside
an older Pi session-restore error. Historical chart rendering is not evidence
of successful new SVG streaming, or of a Pi Durable/OptChat connection.

## Current-source verification

- `npm test` in `services/companyos-durable` with localhost access:
  **80 passed**, no failures or skips. Includes the published last-message
  ranking near-tie, full rendered-byte budget, half-ceiling batching, active
  batch persistence/reopen, and compactor view re-derivation. These establish
  the terminal implementation's fixes for items 1–3, not the separate Pi
  Durable object or a native desktop connection.
- `npm test` in `integrations/company-os-openui`: **24 passed**, no failures or skips.
- `external/company-os-desktop/scripts/verify-openui-document.sh` with the
  revenue fixture: **3 passed**; generated the current production OpenUI
  document builder output, 614,563 bytes. The script substitutes its documented
  fixed theme and does not exercise a running WKWebView.
- Exact current `tag_end`, `complete_prefix`, and existing tests from
  `crates/ui/src/svg_fence.rs`, extracted unchanged into a temporary crate with
  the production 256 KiB limit and roxmltree 0.21.1: **2 passed**. This covers
  complete-child prefix growth and malformed/declaration rejection; it does
  not exercise SVG sanitization, native paint, or transcript integration.

The initial standalone SVG test command failed because sandboxed sccache
returned `Operation not permitted`. A retry inherited the shared target and
waited for its lock; it was cancelled. The final isolated-target command with
`RUSTC_WRAPPER=''` passed. An initial RPC probe without localhost permission
reported IPC unavailable; the authorized localhost probe succeeded. These are
test setup failures, separate from the native HTTP 401 defect.

No production code, credentials, permissions, database migrations, or installed
application files were changed. No commit or push was performed. Pre-commit
and pre-push hooks were skipped. Shared-tree doctor passed with zero fatal
issues and two warnings for unrelated untracked migrations.
The post-edit drift guard exited zero; TypeScript safety passed for 808 source
files and 11 strict configurations. It reported two warnings about shared
generated-file and onboarding edits outside this QA report's scope.

## Remaining work

Use a completed current desktop/runtime build with the supported desktop task
credential flow, confirm successful run admission, then repeat the native SVG
test. Verify partial growth, completion, source fallback, interactive visual
controls, and reopen persistence in that actual build. Investigate the blank
terminal-error update separately; the current source alone cannot establish
that the older installed UI is fixed. Do not certify live visuals from these
passing component tests.
