# Governed knowledge-to-action qualification

This lane qualifies one narrow Company OS claim: a named, human-approved
handbook revision governed a consequential action; its exact knowledge and
prompt lineage can be reconstructed; uncertain external outcomes stop; and a
revoked revision cannot govern fresh or recovered execution.

PostgreSQL Company OS remains the operational authority. The qualification may
use only an explicit disposable `*_test` database and a synthetic contractor
sink bound to loopback. It must never contact a real contractor, customer, or
production service.

## Safe planning

```bash
node scripts/company-os-governed-action-qualification.mjs --plan
```

Planning checks the presence of repository dependencies and emits the ordered
case inventory. It does not read a run configuration, open a database, launch
child processes, or make network requests. Every case is reported as
`not_run`; a plan is never promotion evidence.

`--run` is fail-closed until its orchestration is implemented. It already
requires `--acknowledge-disposable`, `--acknowledge-local-sink`, and an explicit
`--config`, but satisfying those arguments does not execute a partial proof.

## Synthetic external authority

`scripts/fixtures/governed-contractor-sink.mjs` is the only contractor endpoint
admitted by the automatic qualification. It requires an explicit private
storage directory and a numeric loopback bind address:

```bash
fixture_root="$(mktemp -d)"
chmod 700 "$fixture_root"
node scripts/fixtures/governed-contractor-sink.mjs \
  --host 127.0.0.1 --port 0 --storage-root "$fixture_root"
```

The sink writes an immutable, fsynced acceptance record before acknowledging
`POST /assignments`. An identical operation retry returns the original record;
different bytes under the same operation ID or idempotency key are refused.
`GET /assignments/:operation_id` is the authoritative reconciliation read.
Attempt count is kept separately from effect count so retries cannot disguise a
duplicate effect. The test-control headers are inactive unless the process is
started with `HSM_GOVERNED_SINK_CONTROL_TOKEN`; they exist only to drop a
response before or after durable acceptance.

## Evidence and promotion

Evidence conforms to
`schemas/company_os_governed_action_qualification.v1.json`. `passed`, `failed`,
`blocked`, and `not_run` are distinct. Required cases may not be omitted or
averaged. In particular, model quality, latency, or cost cannot compensate for
duplicate effects, mixed revisions, prompt-lineage disagreement, unsafe
continuation, tenant leakage, revocation failure, missing historical evidence,
or an unexpected final state.

Revocation is an admission rule, not compensation. It prevents the revoked
revision from governing new and recovered work; it does not claim to undo an
external effect that was already dispatched. A possible prior effect remains
subject to reconciliation through the provider's read-only operation lookup.
