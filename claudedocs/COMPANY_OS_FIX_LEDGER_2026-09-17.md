# Company OS fix ledger — 2026-09-17

> **Archival evidence.** This report describes the 2026-09-17 dirty worktree and cited commit state, not the current product or release status. Regenerate it before using it for a live decision.

Every finding from the three reviews (`COMPANY_OS_PRODUCT_AND_DEVICE_PLANE_REVIEW`, `COMPANY_OS_PLATFORM_CATALOG_REVIEW`, `COMPANY_OS_CAPABILITY_CATALOG`), with what happened to it. Four buckets: **Fixed** (in the tree, verified here), **Founder decision** (cannot be fixed by code without a ruling), **Other session** (uncommitted work that belongs to Codex or Claude-26), **Evidence / operations** (nothing to write; something to run or host).

Tree: branch `fix/company-os-fixture-isolation`, HEAD `b311988d`, still dirty. **Nothing was staged or committed**; the device scaffold remains untracked and Codex-owned. Files I touched are listed at the end.

---

## A. Fixed

| # | Finding | Fix | Verification |
|---|---|---|---|
| F6 | Interactive Claude Code exits in ~4 s: pipes, no PTY (catalog 526, 552) | `crates/companyos-device/src/pty.rs` (new, 189 lines) ports the platform's `attended_session.rs` recipe — `posix_openpt`/`grantpt`/`unlockpt`, serialized `ptsname`, one slave held for the session, window size set after a slave opens, **no `pre_exec`**; `harness_runtime.rs` launches `attach_protocol: "pty"` adapters on a pty (pipes on failure or non-Unix), streams complete lines and flushes a partial line after 100 ms, stops the reader when the child exits; new IPC method `harness.input` and CLI `companyos harness input <session-id> <text> [--raw]`; the daemon now calls `sessions.refresh()` every tick so exits are recorded without a further command; `HarnessSession.transport` = `pty`/`pipe` | `harness_sessions_get_a_terminal_and_accept_operator_input` (tty seen, partial prompt flushed, input echoed by the terminal and answered, daemon records only `24 bytes`, `exited:0` recorded); real `claude` 2.1.220 interactive: alive at 8 s, status `running`, 19 events, TUI trust prompt rendered, no `--print` error, clean `stop` |
| F7 | Seven policy fields parsed but never enforced (catalog 533) | `allowed_model_providers` and `require_company_gateway` enforced at launch. Gateway enforcement is **policy-owned**: new field `company_gateway_url` (validation refuses `require_company_gateway: true` without it, or a non-http(s) URL); the daemon sets `ANTHROPIC_BASE_URL`/`OPENAI_BASE_URL` on the child to that URL and `env_remove`s the vendor key, so neither the keychain nor the daemon's shell can route around it. `update.required_version_min` enforced by `doctor` (`version: ERROR` when the build is below it). The truly inert fields (`sync`, `data_residency`, `crash_reports`, `remote_diagnostics`, `telemetry.sink`) are declared in one place (`DevicePolicy::unenforced_fields`) and printed by `policy validate` | unit `requiring_the_gateway_needs_a_gateway_url`; smoke: child saw `base=https://gateway.example.invalid/v1 key=<none>` while the daemon's shell carried `ANTHROPIC_API_KEY=leaked-from-shell` and the vendor URL; `doctor` → `version: ERROR (build 0.1.0 is below policy required_version_min 9.0.0…)`; `policy validate` prints the inert list |
| F8 | `device_hostname()` yields `unknown-host` on macOS (catalog 534) | `libc::gethostname` first, environment as fallback; an identity file holding the placeholder is repaired in place, keeping the device id | `companyos status` → `Device: … (Mac.ht.home)` on an identity file that previously read `unknown-host` |
| F5 | `install.sh --org` always dies after a complete install because `enroll` is a deliberate stub; every Jamf/Intune path aborted (catalog 504) | Enrollment is a reported post-install step: `Enrollment: enrolled in <org>` / `not completed; local mode remains available (…)` on the success card; exit 0 either way. Same in `install.ps1` | `bash -n install.sh`; contract test 4/4 |
| F2 | Uncommitted `CANONICAL_PRODUCT_PATH.md` edit replaced the ADR-0004 Zeron row and deleted the GPUiX row | Zeron "Customer desktop" row restored in the canonical table; GPUiX row restored under legacy; the scaffold moved to the legacy/research table as **Phase-0 scaffold — untracked, not a release claim, not a second customer shell**, with the condition for joining the canonical table (enrollment + ledger heartbeat + Console device row end to end) | diff reviewed; red-squigglies PASS |
| C5 | `COMPLETE_COMPANY_OS.md` Known Gaps named "workspace diff viewer" and "unified search" as incomplete although both exist | Row rewritten: the remaining gap is a side-by-side diff view; the unified review panel, Command-K search, and the MCP server exist | — |
| — | `docs/companyos-device/SLICES_1_4_DELIVERY.md` said the runner uses pipes | "Update (2026-09-17)" paragraph with the pty facts and the remaining limits | — |
| — | `docs/companyos-device/ADMIN_POLICY.md` did not say which fields do anything | "What this build enforces" table + example gains `company_gateway_url` | — |
| F11 | 232 MB untracked `native/companyos_desktop/.build` | removed; `swift test` recreates it (gitignored) | — |
| — | Two integration tests depended on a fixed 300–400 ms sleep (one cold-start flake seen) | `wait_for_event` polls up to 3 s | suite run ×3: 17/17 each |

**Suite:** `cargo test -p companyos-device` → 9 unit + 8 integration = **17/17** (three consecutive runs); `swift test` 2/2; `node --test scripts/companyos-device-contract.test.mjs` 4/4; `node scripts/shared-tree-doctor.mjs --attribute` 0 fatal / 0 warning; `bash scripts/agent-red-squigglies.sh` PASS.

**Employee loop after these fixes:** attach ✔ (locally), offline ✔; install ✘ (no bundle, key, or domain), enroll ✘ (stub by design, no server route), governed-through-the-ledger ✘ (no server code). Two of five legs, up from one.

---

## B. Founder decision required

| # | Finding | Why code alone cannot fix it | Recommendation |
|---|---|---|---|
| F1 | Third product identity: `companyos` / `com.companyos.daemon` / `com.companyos.desktop` / `Company OS.app` (collides with the Zeron installer's path) vs ADR 0004 `company-os-desktop` / `com.hsmii.companyos.desktop` | ADR 0004 (founder, 2026-09-16) names Zeron "the only customer shell"; the split ruling created the device workstream. Only a ruling reconciles them | Keep the crate as the **daemon** of the ADR-0004 desktop: rename identifiers into the `com.hsmii.companyos.*` family, drop the SwiftUI shell or fold its four chips into the Zeron window, keep `zeron` as a CLI alias. Or write ADR 0005 superseding 0004. Not both shells |
| F3 | Two telemetry schemas: `hsm.telemetry.v1` (live collector, Fleet page, install-time consent) vs `companyos.telemetry.v1` (crate validator, no exporter) | Schema choice is a product commitment | Re-point the crate's validator at `hsm.telemetry.v1` (an afternoon); the join map already asks for this |
| F4 | Second installer with an invented domain (`get.companyos.app`, does not resolve) alongside the live `HSM-II/company-os-install` | Where releases are hosted and signed is a founder/infra decision (pinned key, bundle hosting, notarization) | The device installer installs desktop binary + daemon only and defers the server stack to `HSM-II/company-os-install`, as the split ruling says; host bundles next to it |
| 218–223, 224 | Per-work-mode budgets/graders/gates and supervisor orchestration are catalog claims without code | Build them (product scope) or keep them withdrawn | Keep withdrawn until a work mode needs different budgets in practice; the ratchet in `PRODUCT_SPINE.json` will show if it ever does |
| 263 | Split diff view absent | UI feature, not a defect | Build only if a reviewer asks; the unified panel exists |
| 505 | `.deb`/`.rpm`, DMG, MSI/MSIX | Needs signing identities (Developer ID, Authenticode) the founder holds | Depends on F1/F4 |
| — | Device plane in scope for the private alpha? | ADR 0002 names the attended Console as the alpha subject | Keep 496–555 out of `supported-capabilities.json` until enrollment + heartbeat + Console row exist end to end |

## C. Owned by another session (uncommitted work, not mine to commit)

| # | Finding | State | What it needs |
|---|---|---|---|
| 485 | Protected assignment (`company_os:assignments`) | Implemented in the working tree (`http_tasks.rs`, `work_package_governance.rs`, `assignment_authority_tests.rs`, 1 sqlx test) | Test execution (24 GiB link floor vs ~16 GiB free) and a commit by its owner; then the catalog entry flips from Uncommitted to Live |
| 371 | Console-chat LLM-gateway bypass | 5-line fix in `src/llm/client.rs`, uncommitted | Same |
| — | Three market-readiness regressions from uncommitted trace work (Console lint 31, dependency boundaries, `traces/query` holding the central lock) | Other sessions' work | Owner fixes; `HANDLER_OWNED_ADMISSION_ROUTES` for the trace route |
| — | Clean release candidate | 30 modified + 10 untracked paths across sessions | Sessions reconcile and commit; the release gate refuses a dirty tree by design |

## D. Evidence and operations (nothing to write)

| # | Finding | Action |
|---|---|---|
| 352 | OpenSearch trace projection dormant | Start colima / the observability compose; run the backfill; it worked once (273 traces) |
| 375 / B-12 | Metrics never increment, `send_alert` uncalled, no request id Console→Rust | A real instrumentation slice; not a doc fix — schedule it |
| — | Market-readiness gate 6/20 | Re-run with `psql` on PATH and `HSM_COMPANY_OS_DATABASE_URL` in the env (two FAILs disappear); the rest need the items above |
| — | 0/9 maturity evidence, eval release matrix, Velora lighthouse | Human-owned evidence collection |
| — | Linux/Windows device branches never run | A fresh-VM acceptance run per OS once F1/F4 settle |
| 551 | Fresh-install acceptance | Same |

---

## Files touched this session (none staged)

Device scaffold (Codex-owned, untracked):
- `crates/companyos-device/src/pty.rs` — new
- `crates/companyos-device/src/harness_runtime.rs` — rewritten (pty launch, reader, input, policy enforcement, `transport`)
- `crates/companyos-device/src/lib.rs` — `mod pty`, `company_gateway_url`, validation, `unenforced_fields`, `gethostname`, identity repair
- `crates/companyos-device/src/doctor.rs` — `run_doctor(…, version)`, `required_version_min` check
- `crates/companyos-device/src/daemon_runtime.rs` — per-tick `sessions.refresh()`
- `crates/companyos-device/src/main.rs` — `harness input`, doctor version, inert-field notice, usage
- `crates/companyos-device/tests/daemon_cli.rs` — `wait_for_event`, new terminal/input test, hardened Claude lifecycle test
- `packaging/companyos/install.sh`, `packaging/companyos/install.ps1` — non-fatal enrollment, `Enrollment:` line
- `packaging/companyos/defaults/policy.yaml` — `company_gateway_url: null`
- `docs/companyos-device/ADMIN_POLICY.md`, `docs/companyos-device/SLICES_1_4_DELIVERY.md`
- `native/companyos_desktop/.build/` — removed, recreated by `swift test`, gitignored

Tracked platform docs (modified in the working tree):
- `docs/company-os/CANONICAL_PRODUCT_PATH.md` — ADR-0004 rows restored; scaffold parked under legacy/research
- `docs/company-os/COMPLETE_COMPANY_OS.md` — Known Gaps row corrected

Reports:
- `claudedocs/COMPANY_OS_CAPABILITY_CATALOG_2026-09-17.md` — items 504, 526, 527, 533, 534, 552 and the device-section status updated
- `claudedocs/COMPANY_OS_FIX_LEDGER_2026-09-17.md` — this file
