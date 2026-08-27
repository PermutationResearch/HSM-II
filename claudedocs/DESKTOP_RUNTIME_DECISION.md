# Decision record: desktop app bundled-runtime story

**Bead:** hsm-desktop-app-distribution-jtnk (blocker 1)
**Status:** decided — needs operator ratification before installer work starts
**Date:** 2026-08-27

## Question

The desktop app (`web/company-console-desktop`, Electron shell spawning `hsm_console` + the Next.js console) cannot be a public "download for Mac/Windows" product while `hsm_console` requires a pre-provisioned Postgres cluster with the five-lane startup contract (five lane URLs, NOINHERIT LOGIN roles, migration-owner edges, `hsm_review_ledger_owner`, pre-granted schema privileges). What runtime does the downloadable app ship?

## Options

### A. App-owned embedded Postgres (RECOMMENDED)

The Electron shell owns a private Postgres cluster: per-OS server binaries bundled as `extraResources`, `initdb` into the app data directory on first run, listening on a unix socket (macOS/Linux) or loopback with a generated password (Windows), lanes provisioned by reusing the existing scripted contract (`scripts/company_os_postgres_local.sh`, verified by `scripts/company-os-first-run-check.sh`), migrations applied by `hsm_console`'s own migrate path.

- Pros: preserves the entire security architecture unchanged — 117 trigger-bound append-only ledger tables, RLS cohort, SECURITY INVOKER functions, role separation are all Postgres-feature-load-bearing. First-run is fully scriptable today; nothing new to invent, only to package.
- Cons: ~40–60 MB per-OS server binaries in the installer; the app must manage cluster lifecycle (start/stop with the shell, crash recovery — note the stale-postmaster.pid recovery lesson), and major-version pg upgrades become app-update migrations.

### B. External Postgres prerequisite + first-run wizard

Detect-or-guide: the app checks for a reachable cluster and walks the user through installing one (Homebrew/EDB installer/Docker).

- Pros: no bundled binaries; smallest installer.
- Cons: not download-and-run — the comparison target (Agent Orchestrator) wins precisely because its install is one artifact. Support burden shifts to every user's Postgres install. Acceptable as a fallback path, not as the story.

### C. SQLite / local storage profile

Rejected. The governance layer is not storage-agnostic: append-only enforcement is trigger-per-role, the ledger exemption keys on `pg_trigger_depth()`, tenancy posture is RLS, timeout backstops are session-level per capability role, and grant narrowing interacts with `FOR SHARE` locking reads. A SQLite profile forks the security architecture into a second implementation that every invariant test would have to cover twice. This is the same class of NO-GO as the Dolt assessment (data-branching silent-merge hazard): storage substitutions under the ledger are load-bearing-risk, not portability tweaks.

## Decision

Option A, with B's detection as a degenerate case (if `HSM_COMPANY_OS_DATABASE_URL`-style lane env is present, the shell attaches instead of spawning its own cluster — which is exactly today's dev behavior, so the dev workflow is unchanged).

## Consequences / follow-on order (matches bead blocker list)

1. Shell slice: bundle per-OS pg binaries, first-run `initdb` + lane provisioning + first-run check, lifecycle tied to app lifecycle, data dir under the platform app-data path.
2. Windows `hsm_console` build (Rust target or CI runner) + `electron-builder --win` (nsis), `stage-from-repo.mjs` staging the per-OS binary.
3. macOS signing + notarization (operator-gated: Apple Developer credentials).
4. Release CI publishing versioned artifacts.
5. Landing-page download section — only after 4 produces real artifacts.
