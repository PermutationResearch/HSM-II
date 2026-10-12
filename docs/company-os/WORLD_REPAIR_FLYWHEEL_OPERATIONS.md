# World repair flywheel operations

The world repair publisher is opt-in. Starting it does not authorize inference,
accept a definition, grant world writes, or enable unattended execution.

## Prerequisites and enrollment

Use one existing Beads ledger for one company. Do not initialize a customer
ledger in the engineering checkout. The `.env.br-bv.local` binding selected by
`HSM_BR_BV_BINDING_FILE` must contain exactly the configured `HSM_COMPANY_ID`.
The worker refuses a company override that disagrees with that binding.

Configure `HSM_WORLD_REPAIR_WORKSPACE_ID` with the enrolled workspace UUID. The
ledger identity is the resolved absolute `.beads` directory in the script's
repository. The company owner/admin enrolls that exact pair through
`POST /api/company/companies/:company/world/repair-enrollment`:

```json
{
  "workspace_id": "11111111-1111-4111-8111-111111111111",
  "ledger_path": "/absolute/company/workspace/.beads",
  "observe": true,
  "publish": true,
  "unattended": false
}
```

Before publication, merge `config/world-repair-beads-policy.example.yaml` into
that ledger's existing `.beads/policy.yaml`, preserving all existing requirements.
The four world-repair closure gates must apply to both open and in-progress
repairs. The publisher refuses absent requirements; the governed wrapper refuses
closing a world-repair bead with missing or unsatisfied gates. Ordinary beads
retain their existing closure behavior.

Keep unattended policy false during initial rollout. This API needs the
existing Company OS principal/API authentication. The publishing executor uses
the same company-bound executor token and owner-approved worker identity as the
Beads outbox worker; it does not borrow the owner's binding-file token.

For reviewed unattended operation, enrollment must also select `builder_agent_id`
with the active company agent UUID. The publication policy binds that builder and
its immutable human decision receipt; the canonical repair task receives that
assignment. Configure the worker's principal as this selected builder. A separate
publisher principal can publish, but cannot impersonate the selected builder to
claim or dispatch repairs.
The selected publisher/builder also needs the existing scoped task and assignment
delegations required by canonical task creation. Reviewed repair enrollment does
not replace those delegations or supply bootstrap self-authority.

The worker requests a server-prepared claim only for published canonical repairs.
Claim preparation requires the fresh complete Beads/bv evidence from the existing
periodic sync; a 409 leaves the repair waiting for that evidence or readiness.
The existing outbox boundary applies the revision-guarded `br` claim and observes
it. Lost receipts recover from the exact bead's status and builder assignee without
another claim write. After claim settlement, the server selects either the native
worker route or external adapter wake for Pi. The worker calls that ordinary route
with the same builder principal, preserving its normal approval and paid admission.
A running repair or one awaiting human review produces no new dispatch.

Required configuration:

- `HSM_COMPANY_ID` in the selected binding file.
- `HSM_WORLD_REPAIR_WORKSPACE_ID` in the environment or binding file.
- `HSM_BEADS_OUTBOX_EXECUTOR_TOKEN` from the configured executor enrollment.
- Existing API bearer configuration and `HSM_CONSOLE_URL` when nondefault.
- Installed real `br` for publication and `bv` for existing projection sync.

The backend requires living-world, beads-bridge, flywheel and execution support
for the complete repair lane. Publication enrollment alone grants neither a
repair model budget nor definition acceptance authority.

## Check, drain, or supervise

Run from the enrolled checkout:

```bash
node scripts/company-os-world-repair-worker.mjs --config-check
node scripts/company-os-world-repair-worker.mjs --once
```

`--config-check` checks local company/workspace/ledger binding only. It does not
prove server enrollment, connectivity, migrations, or runtime readiness.
`--once` verifies server enrollment, intakes a bounded failure batch, and
publishes eligible episodes. Pending executor identity approval remains visible
in the existing Governance enrollment surface.

For Company OS launcher supervision, explicitly opt in:

```bash
HSM_WORLD_REPAIR_WORKER=1 bash scripts/company-os-up.sh
```

The default is off. The launcher records `world-repair-worker.pid` and logs in
the configured Company OS auth home, restarts exited children with bounded
backoff, and sends SIGTERM then waits on shutdown. The worker finishes its
current bounded drain before stopping; its polling delay wakes on SIGTERM.
To run the publisher separately, omit `--once`; use only one supervising parent.

The worker always publishes the server's immutable create payload through
`br-governed.mjs ensure-world-repair`, then reports its typed intent/lease and
exact readback. Publication observation owns atomic repair task creation.
Existing `br`/`bv` sync recognizes world references and reuses those tasks,
without creating a generic Codex task while publication is pending.

## Recovery and evidence

A lost `br create` response is recovered by exact external-reference lookup
under the governed mutation lock. A lost server observation response is
recovered on the next drain with the same immutable payload and existing bead.
Payload changes, malformed tenant references, duplicate references, incomplete
readback, or a held mutation lock refuse publication. Failed confirmation is
reported as ambiguous; the worker does not fabricate success.

Only human-reviewed prerequisite episodes become work blockers. Definition call
relationships remain context. An unresolved reviewed prerequisite prevents bead
creation; the publisher adds verified `blocks` edges before making a new bead
runnable. Closed historical prerequisites receive a `related` context edge.

A server-issued stale-close reconciliation intent permits the worker to reopen
that exact bead with an optimistic revision guard. Two matching open readbacks
precede server observation; tombstones and unrelated external references are
refused. The original close history and the reason for reopening remain in Beads.
The exact observed reopen returns the task to blocked human review. A still-pending
verifier is cancelled with a finished error snapshot and a non-success receipt; a
completed verifier remains successful historical evidence. Neither state authorizes
a new close. A reasoned human retry starts a fresh generation and candidate review.

Do not reset `.beads` or delete a live lock. Investigate its recorded owner and
reconcile durable intents, actual bead state, and server observations. Definition
acceptance alone does not settle the task. Closure requires the server's fresh
verification/completion predicate and the existing governed external-close saga.

All gate publication goes through the governed wrapper. Select the intended
transition explicitly when reporting closure evidence:

```bash
node scripts/beads-verification-gates.mjs record BEAD_ID \
  --gate world_regression_verified --status pass --provider world-verifier \
  --evidence receipt:EXACT_RECEIPT_ID --to closed
```

The worker automatically publishes exact server verification generation/digest
verdicts, checks their readback, and observes the typed gate intent. It records
failures as well as passes and reuses matching records on retry. Closure authority
remains blocked until the server observes matching current evidence.

A gate note is evidence in Beads; it cannot replace server-side verification.
The worker never assigns `company-os-auto` merely because a bead is a repair.

## Local verification evidence

Real disposable `br` ledgers cover ensure reuse, immutable mismatch refusal,
lost create response recovery, lost server observation response recovery, and
governed gate recording with explicit transition selection. Network transport
is replaced in the worker tests; no production Beads ledger is mutated.

```bash
node --test scripts/world-repair-bead.test.mjs \
  scripts/company-os-world-repair-worker.test.mjs \
  scripts/beads-verification-gates.test.mjs
node --test scripts/sync-br-bv-company-os.test.mjs \
  scripts/company-os-supervision.test.mjs
```

These script tests do not establish a live PostgreSQL-to-model repair, desktop
acceptance, production deployment, or provider-cache savings. Report those
separately with their actual receipts.

To pause publishing, turn off launcher opt-in and restart the launcher, or
SIGTERM the standalone worker. Retained failures and pending intents remain
available for later reconciliation. Revoke server `publish` enrollment to stop
new publishing authority independently of process lifecycle.


## Human recovery and authority changes

An owner/admin may retry an episode with a recorded reason. Each reviewed retry
adds three builder attempts, up to thirty for that episode; normal company capacity,
budget, capability, and approval checks continue to apply. Retrying is refused
while a builder is running or canonical settlement is pending.

If accepted dependencies changed, use the Console's explicit dependency review
checkbox, or submit `{"note":"review reason","rebase_dependencies":true}` to the
repair retry endpoint. This pins current accepted heads for the new generation and
requires a new candidate and human acceptance. It does not manufacture an expected
result or turn a dependency-only fix into a successful authored repair.

Pause `observe`/`publish` using the enrollment endpoint and resume with the same
workspace, ledger, and unattended setting. The original authority identity remains
stable while each human review receives its own receipt. Finish or explicitly
disposition unresolved work before changing workspace, ledger, or unattended
execution authority. A policy pause is serialized with publication and settlement,
so a stale policy check cannot authorize a later close.

The deterministic verifier refuses work above 1,000 retained occurrences or the
64 MiB reproduction/world snapshot bound. These are visible review conditions;
no occurrence is silently excluded to make a repair pass.

Implementation rollout gate: unattended Pi dispatch still requires its wake
prompt. The exact proposal and private-context scope are recorded in
`artifacts/world-repair/PENDING_PI_WAKE.md`; the runtime prompt edit awaits
owner authorization for one named company, builder, registered Pi URL, and
repair episode, including the exact permitted fields. A general rollout request
is not that authorization. Require host-mediated episode/task/run scope checks;
the prompt alone is not an access boundary. Keep the supervised worker disabled
until that binding and the remaining acceptance gates pass.
