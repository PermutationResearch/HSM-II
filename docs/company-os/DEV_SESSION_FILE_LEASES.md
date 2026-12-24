# Dev-session file leases: design note

Bead: `hsm-flywheel-guide-adoption-ydfh.4`. Status: **decisions taken
2026-10-06 (see the end); phase 1 implemented on
`feat/dev-session-file-leases`.**

## Problem

Several Claude Code and Codex sessions edit one checkout at the same time. The
rules for that are in AGENTS.md ("Shared Working Tree"). Breakage is caught
after the fact by `scripts/shared-tree-doctor.mjs`. Nothing tells a session,
_before_ it edits a file, that another live session is editing it.

Company OS already has the right primitive, but these sessions never use it.

## What exists (read from the code)

- `src/company_os/agent_file_leases.rs` provides Postgres leases scoped by
  `company_id`.
  - Modes are `exclusive`, `shared` and `advisory`. Advisory never blocks and
    is never blocked.
  - Each lease carries a fence token. Renew and release require the exact
    fence.
  - Each exclusive acquire bumps a generation.
  - Expiry is lazy, on a TTL of 1 s to 24 h.
  - `acquire_rename` takes both sides of a rename atomically.
  - Every transition is receipted into `company_os_agent_file_lease_events`
    and `governance_events`.
  - Conflict identity is `lower(path)`.
  - Paths must pass `hsm_hashline::validate_path`: repo-relative, no `..`, no
    leading or trailing `/`.
- Callers are runtime workspace effects only: `workspace_files.rs` and
  `workspace_effect.rs`.
- `GET .../admission-control/lease-conflicts` projects active holds and 24 h
  conflicts. The Console Admission page shows them.
- There is **no HTTP route that acquires a lease.** The hook admission route
  (`agent_hooks.rs`, `POST .../agent-hooks/admission`) checks the _task_
  checkout (`tasks.checked_out_by`), not file leases.
- `acquire` is **not re-entrant.** A second exclusive acquire by the same
  holder conflicts with its own active lease. A session that edits a file
  twice must renew, not re-acquire. `active_lease(pool, company_id, agent_id,
  path)` exists for that lookup.
- Both harnesses already run `.codex/hooks/company_os_governance_hook.py` on
  every `PreToolUse` and `PostToolUse`.
  - Outside a governed task it runs in `audit` mode.
  - It classifies tool effects (`classify()`) and already talks to Company OS.
  - It receives `session_id` on stdin.
- The checkout is already bound to a company for Beads projection through
  `.env.br-bv.local`, which holds `HSM_COMPANY_ID`. When this was written it
  also held an owner's `HSM_PRINCIPAL_TOKEN`; see the status note below.

## Proposal

### 1. Client: extend the existing governance hook

Add a dev-lease step to `company_os_governance_hook.py`. Do not add a third
hook. The step runs only when all of these hold:

- the mode is `audit` (governed tasks keep their current `enforce` path);
- the tool is a structured file edit: `Edit`, `Write`, `MultiEdit` or
  `NotebookEdit` in Claude, `apply_patch` in Codex;
- a company binding is present (environment, or `.env.br-bv.local` at the repo
  root).

On `PostToolUse` of a structured edit it calls `ensure` (below) for the paths
the edit touched. That is the event whose `additionalContext` reaches the
model; see "As implemented". A `SessionEnd` hook (both harnesses have one)
calls `release-session`.

**Why this hook:** it already runs in both harnesses, already parses tool
input, and already holds the Company OS transport, redaction and timeout code.
A new hook would duplicate all of that.

### 2. Server: two routes beside agent-hooks admission

- `POST /api/company/companies/:company_id/agent-hooks/file-leases/ensure`
  - Body: `{ agent_id, paths: [..], ttl_seconds }`.
  - For each path: if `active_lease(agent_id, path)` exists, `renew` it with
    its fence; otherwise `acquire` it in `exclusive` mode.
  - A rename (from `apply_patch` move, or `git mv` if covered later) uses
    `acquire_rename`.
  - Response: per path, `acquired | renewed | conflict { holder_agent_id,
    holder_mode, holder_expires_at }`.
  - Fences never leave the server, so the hook keeps no state.
- `POST .../agent-hooks/file-leases/release-session`
  - Body: `{ agent_id }`.
  - Releases every active lease the agent holds, each receipted.

Both routes go through the central mutation middleware like admission. Bounds:
at most 32 paths per call, and TTL within 60–3600 s.

### 3. Identity

- `agent_id` = `dev:<harness>:<session_id>`, for example
  `dev:claude:b5cd6ae0-...`.
- A conflict message shows the holder's harness and session id, plus the age
  of its lease.
- A forked session gets a new id, so it conflicts with its parent. That is
  intended: they are two writers.

### 4. Path key: per checkout

The lease path is `checkouts/<checkout-key>/<repo-relative path>`.
`checkout-key` is the first 12 hex digits of
`sha256(git rev-parse --show-toplevel)`.

Two worktrees are separate files on disk, so editing `src/x.rs` in both is not
a shared-tree conflict. It is a future merge conflict, which is a different
problem. The prefix passes `validate_path`.

### 5. Behaviour

| Situation                                      | Result                                                                                                                                                                                           |
| ---------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Path free                                      | lease acquired; edit proceeds                                                                                                                                                                    |
| Same session edits again                       | lease renewed; edit proceeds                                                                                                                                                                     |
| Another live session holds it                  | **phase 1:** edit proceeds, the agent sees `Shared tree: <path> is being edited by dev:codex:<id> (lease 4 min old, expires in 11 min)`. **Phase 2:** `PreToolUse` denies, with the same reason. |
| Company OS down, slow (>300 ms), or no binding | fail open. The edit proceeds with one warning per session.                                                                                                                                       |
| Session crashes                                | its leases expire within the TTL                                                                                                                                                                 |
| Session ends                                   | `release-session`                                                                                                                                                                                |

- TTL is 15 min, renewed on every edit to that path.
- Phase 1 runs until the receipts show how often real conflicts happen and
  whether any are false positives. Then you decide on phase 2.

### 6. shared-tree-doctor

When the doctor attributes a dirty file, it reads `lease-conflicts` (already
exists, read-only) and names the session holding the lease. This matches the
bead's acceptance criteria.

## Limits, stated

- Edits made through `Bash` (`sed -i`, heredocs, scripts) are not leased.
  `shared-tree-doctor` stays the backstop for those.
- Leases are advisory to the filesystem. A session with hooks disabled is
  invisible.
- One known issue: `agent_file_leases::tests::opposing_concurrent_renames_do_not_deadlock`
  was flaky under parallel test threads (2026-07-23 comment on
  `hsm-agent-flywheel-operator-rollout-bat`). The new route tests must not
  depend on it, and the flake should be fixed or understood before the rename
  path is relied on.

## Tests, when approved

- **sqlx, against the 5499 test cluster:**
  - two agent ids → the second gets a conflict naming the first;
  - the same agent → renewed, not a conflict;
  - `release-session` releases all leases and receipts each;
  - after the TTL a second agent can acquire;
  - a cross-company principal gets 403.
- **Hook unit tests:** use the existing `StubTransport` pattern in
  `test_company_os_governance_hook.py`. Cover conflict→warning (phase 1),
  timeout→fail open, no binding→no call, and governed `enforce` mode
  unchanged.
- Each new test must be shown red without its fix.

## Decisions (taken 2026-10-06)

The operator accepted the recommendations:

1. **Fail open.** Company OS down, slow (over 300 ms), or no binding: the edit
   proceeds. After a failure the hook skips calls for 60 s and warns once per
   session.
2. **Per-checkout key.** `checkouts/<first 12 hex of sha256(toplevel)>/<path>`.
   The server refuses dev-session lease paths outside `checkouts/`, so they
   never collide with runtime workspace leases on plain paths.
3. **Phase 1 only: warn, never deny.** Deny is decided later, from the
   receipts.
4. **Principal: the checkout binding's `HSM_PRINCIPAL_TOKEN`.**
   - It is read from `.env.br-bv.local`, falling back to the main checkout's
     copy for linked worktrees. It is never read from the environment, which
     would switch the governance hook into enforce mode.
   - The holder is `<actor>/dev:<harness>:<session_id>`, so a principal can
     renew or release only its own sessions' leases.
   - Follow-up: move to the CLI device-session grant
     (`claudedocs/cli-authorization-ux-2026-09-30.md`).
   - **Status 2026-12-23: off by default.** The Beads projection no longer
     needs an owner token (hsm-ym6r), so new bindings do not hold one and the
     hook makes no calls. The Beads worker's identity must not be used here: it
     has no workspace-file scope. Leases return with that follow-up.

## As implemented (phase 1)

- **Routes:** `POST .../workspace/file-leases/ensure` and `.../release-session`
  in `src/company_os/dev_session_leases.rs`. They sit under `/workspace/`, so
  the central guard admits them with `SCOPE_WORKSPACE_FILES`. Each handler
  re-resolves the principal with the workspace routes' own check
  (`authorize_workspace_mutation_tx`).
- **Hook:** `.codex/hooks/dev_session_leases.py`, called by the governance
  hook in `audit` mode only. Governed `enforce` and run-grant paths are
  untouched.
- **Warning delivery:** the warning reaches the model through `PostToolUse`
  `hookSpecificOutput.additionalContext`, after the edit, because tool-hook
  stdout never reaches the model. For a warn-only phase this costs nothing.
  Phase 2 (deny) would move the check to `PreToolUse`.
