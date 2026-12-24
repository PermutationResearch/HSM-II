# Beads projection sync without an owner token (hsm-ym6r)

Status: **approved 2026-12-23; slices 1 to 4 built on
`feat/beads-projection-identity`. Slice 5, the live setup, is the owner's.**
Builds on `docs/plans/2026-10-07-beads-outbox-worker-enrollment.md` (hsm-r1bi).

## Summary

`scripts/sync-br-bv-company-os.mjs` copies the Beads ledger into Company OS
tasks. It signs in with an owner token stored in `.env.br-bv.local`. That token
cannot refresh, and it was rejected on 2026-10-07.

The proposal:

1. The sync uses the identity the outbox worker already enrolls. One approval
   covers both, and the token refreshes itself.
2. That identity still has no delegations. One new server route lets it do
   exactly one thing: bring Bead-linked tasks in line with the ledger.
3. The owner token leaves the binding file.

## Why not the delegated token the Bead suggests

`hsm-ym6r` proposes a second enrollment kind holding a `company_os:tasks`
delegation. In the current code that would not work, and it would grant too much.

- **State changes would be refused.** `PATCH /tasks/:id/state` needs a human
  owner/admin. The one exception lets an agent move a task it created itself
  (`agent_own_task_state_authority_tx`, `src/company_os/http_tasks.rs`). The
  existing projected tasks were created by the owner identity.
- **Task creation needs a second scope.** The sync sets `owner_persona`, which
  also requires `company_os:assignments`, plus an org-chart exception like the
  one the desktop worker has.
- **It is too wide.** Those scopes cover ordinary tasks too, not only the ones
  linked to Beads.

It would also mean changing the shared delegation constraint, which seven
migrations have already defined or redefined. The approach below avoids that.

## Design

### 1. Share the outbox worker's identity

The sync calls `createWorkerIdentity` from
`scripts/lib/beads-outbox-worker-identity.mjs` with the same store file. The
world repair worker already does this.

A separate identity would add little protection. Both processes run on the same
host, as the same user, with the same executor credential. It would cost a
second table or kind column, a second approval and a second Console card.

The trade-off: revoking the identity stops the outbox worker, world repair and
the sync together. To stop only the sync, set `HSM_BEADS_PROJECTION_SYNC=0`.

**Required fix to the shared library.** A refresh revokes every live access
token of the worker. If two processes get a 401 together, the second refresh
cancels the first one's new token. `accessToken` must take the rejected token
and refresh only if the store still holds that same token. Otherwise it returns
the newer stored one.

### 2. One new route

`POST /api/company/companies/:company_id/beads/projection/apply`

Admission, all inside the handler's transaction:

- the host executor credential for this company, and
- an active `beads-outbox-worker` agent, or an owner/admin operator for
  break-glass. This is the rule the outbox list route already uses.

**Correction made while building.** The central mutation guard refuses any agent
without a delegation, and enforcement is on by default. So the worker would have
been refused here, and also on the evidence and reconciliation routes, which the
first draft wrongly said already accept it. The guard now waives the delegation
for one caller only: the active enrolled worker, holding this company's
executor credential, on exactly these three paths. Every other guard step still
applies, and each handler authenticates again in its own transaction.

Request, at most 50 Beads per call:

```json
{
  "reconciliation_id": "uuid",
  "source_revision": "the existing epoch revision string",
  "beads": [
    {
      "bead_id": "hsm-ym6r",
      "status": "open",
      "ready": true,
      "updated_at": "2026-10-07T05:07:15Z",
      "title": "...",
      "specification": "...",
      "priority": 80,
      "capability_refs": [{ "kind": "ticket", "ref": "hsm-ym6r" }]
    }
  ]
}
```

The caller sends **facts about the Bead, never a target task state**. It cannot
choose an owner, a checkout, a human gate or a task id. Unknown fields are
refused. `capability_refs` accepts only the kinds the sync sends today:
`skill`, `ticket`, `mode` and `label`.

For each Bead, in its own transaction, the server:

1. takes the company authority lock and re-checks the identity;
2. holds that lock until it commits, so two calls cannot create two tasks;
3. creates and links a task if the Bead is live and has none, with the fixed
   owner `codex`. A closed Bead with no task gets none; today it gets a task
   that is then cancelled;
4. applies the table below through `task_state::transition_tx`;
5. writes a receipt naming the worker, the Bead and the source revision.

World repair Beads (`companyos-world-repair:` references) stay excluded. Their
own publication route creates those tasks.

### 3. State rules

These move from JavaScript into Rust, and the JavaScript copy is deleted.

| Bead                                   | Linked task                               | Result                |
| -------------------------------------- | ----------------------------------------- | --------------------- |
| closed or tombstone                    | open, blocked                             | cancelled             |
| in progress, one live linked task      | blocked                                   | open                  |
| in progress, one live linked task      | open, in progress                         | unchanged             |
| any other live Bead, ready             | blocked                                   | open                  |
| any other live Bead, not ready         | open                                      | blocked               |
| any, if the task would have to change  | running run or live checkout              | deferred              |
| any                                    | close pending                             | deferred              |
| any                                    | waiting for a person, or `requires_human` | **held, never moved** |
| closed or tombstone                    | done, closed, cancelled                   | unchanged             |
| live, and changed after the task ended | every linked task has ended               | **new linked task**   |

A task left in progress with no run and no live checkout follows the open and
blocked rows.

The two bold rows change today's behaviour:

- **Held for a person.** The owner token can currently move such a task. A
  machine identity must not release a human gate.
- **Reopened Bead.** Today the sync asks to revive the old task, even a cancelled
  one, although the transition table gives `cancelled` no exit. A new task keeps the
  old one's history intact. The timestamp condition stops a stale snapshot from
  creating a duplicate just after a normal close. When the projection itself ended
  the task, it compares with the Bead time it acted on, not the clock time.

The response lists at least one outcome per Bead, with the task's state: `created`, `moved`, `unchanged`,
`deferred`, `held` or `refused`, with a reason. One bad Bead no longer stops the
rest. The run still reports failure if anything was deferred, held out of step
or refused, so health never shows a false success.

### 4. What the sync stops doing

| Today                                                               | After                                                                          |
| ------------------------------------------------------------------- | ------------------------------------------------------------------------------ |
| Creates the company and saves its owner token                       | Exits with setup instructions if no company is bound                           |
| Creates the `codex` agent                                           | Owner creates it once; the route answers `projection_owner_missing` until then |
| `POST /tasks`, `POST /beads/correlations`, `PATCH /tasks/:id/state` | The new route                                                                  |
| Sends `actor: "owner"`                                              | Server records the enrolled worker                                             |
| Rewrites the binding file every run                                 | Never writes it                                                                |

Bead evidence and reconciliation events keep their current routes. Only tasks
that are in step get fresh evidence, so nothing is claimed on one that is not.

### 5. The binding file

`.env.br-bv.local` keeps `HSM_COMPANY_ID`, `HSM_BEADS_OUTBOX_EXECUTOR_TOKEN` and
`HSM_FLYWHEEL_AGENT_REF`. `HSM_PRINCIPAL_TOKEN` is ignored by the sync, with one
warning if present.

Two other readers must change in the same work:

- `scripts/open-br-bv-tldraw.sh` and `generate-br-bv-decision-envelope.mjs` use
  the owner token for board reads. They switch to the shared identity.
- Dev-session file leases read the token to warn when two sessions edit one
  file. They need `company_os:workspace_files`, which this identity must not
  have. **They stay off until they get their own sign-in**, already noted as a
  follow-up in `docs/company-os/DEV_SESSION_FILE_LEASES.md`.

`--refresh-binding` exists only to replace the owner token, so it is removed.
`--check-binding` stays and checks the enrolled identity.

### 6. When access is revoked

- The sync logs an alarm, opens a new enrollment request and prints the code.
- It keeps retrying and changes nothing until someone approves.
- `flywheel/projection-health` gains the status `enrollment_required` when the
  sync has gone quiet (`never_run`, `stalled` or `stale`) and no worker holds a
  live token. A revoked worker cannot report its own failure, so the server has to
  work this out. Before, it would only show `stale` after 10 minutes.

## What this identity can still do

A Bead labelled `company-os-auto` becomes a task marked `unattended`, which the
leased worker may run. So **anyone who can label a Bead can start unattended
work**. That is already true today and this design keeps it. `hsm-6j5k`
(unattended workers that never finish) is still open, so leave the label unused
until that is fixed.

## Database

No migration was needed. The tests run the route under the runtime database role.

## Work slices

1. Shared library: refresh only the rejected token, with a two-process test.
2. Rust: the route, state rules, exact guard match and auth classification.
3. Sync: use the identity and the route; delete the replaced code.
4. Health status, board readers, launcher message and docs.
5. Live setup with the owner.

Slices 1 to 4 land together. The sync needs the new server, so the server is
released and restarted first.

## Tests

Each is shown failing without its fix.

1. Under the runtime database role, the worker creates, links, blocks, unblocks
   and cancels a Bead's task.
2. The worker's token is refused on `POST /agents`, `POST /tasks`,
   `PATCH /tasks/:id/state` and a policy route.
3. The new route refuses: no executor credential, another agent's token,
   another company, an unknown field, more than 50 Beads.
4. Every row of the state table, including a human-held task that stays put.
5. Two simultaneous calls for one new Bead create one task.
6. A stale snapshot after a normal close creates no second task.
7. Two processes refreshing together both end with a working token.
8. Revocation stops the sync and health shows `enrollment_required`.
9. End to end: extend `scripts/beads-outbox-worker-smoke.sh` to run the sync
   with no `HSM_PRINCIPAL_TOKEN`.

## Live setup

1. The owner recreates `.env.br-bv.local` with the company id and an executor
   token. The file is missing from the main checkout as of 2026-12-23. The
   server and the workers must share the same executor token.
2. Restart Company OS on the new build.
3. Approve the code once under Workspace → Governance.
4. Confirm the `codex` agent is active.
5. Run one sync by hand and read its outcomes before enabling the watcher. The
   first run may cancel tasks for every Bead closed while the sync was down.

To undo it, set `HSM_BEADS_PROJECTION_SYNC=0`. Applied task changes stay in the
ledger with their receipts.

## Not included

- Making Postgres the only place claims happen. Beads stays the authority.
- Agent channels or a ready queue for coding sessions.
- Sign-in for dev-session file leases.
- Support for a second machine.

## Decisions for the owner

1. **Share the outbox worker's identity?** Recommended: yes.
2. **Create a new task when a Bead is reopened,** instead of reviving the old
   one? Recommended: yes.
3. **Leave file-lease warnings off** until they have their own sign-in?
   Recommended: yes, rather than keeping an owner token on disk.
