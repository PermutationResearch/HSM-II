# Governed Beads operations

Beads is the operational work ledger. Reading it is diagnostic; changing it is
a governed mutation that must preserve the shared JSONL/database anchor and
closure evidence.

## Read without mutation

Use raw `br` only for reads, and suppress automatic import/flush when the goal
is inspection:

```bash
br show <bead-id> --json --no-auto-import --no-auto-flush
br list --json --no-auto-import --no-auto-flush
br ready --json --no-auto-import --no-auto-flush
br comments <bead-id> list --json --no-auto-import --no-auto-flush
```

Do not add `--allow-stale` to make contradictory ledger state appear usable.
Diagnose or repair the divergence instead.

## Mutate through the governed wrapper

All creates, updates, comments, dependency changes, closes, reopens, labels,
deferrals, and deletes go through:

```bash
node scripts/br-governed.mjs <br arguments>
```

Always name the target bead explicitly. The wrapper refuses last-touched
fallbacks, explicit database switching, closed blocking dependencies, new
cycles, and concurrent governed mutation. It refreshes the merge anchor only
after the ledger is converged.

Use the dedicated repair when the database and JSONL need a governed anchor
refresh:

```bash
node scripts/br-governed.mjs repair
```

Repair preserves closed historical prerequisites; it is not permission to
rewrite task history.

## Check or refresh the local Company OS binding

Use the saved `.env.br-bv.local` binding and selected API bearer to diagnose
transport authentication, the company principal session, and the company's
exact workspace without synchronizing Beads:

```bash
node scripts/sync-br-bv-company-os.mjs --check-binding
```

The JSON result separates accepted transport from a rejected principal. A
principal-session HTTP 401 means the selected credential is invalid, expired,
revoked, inactive, or bound to another company; API health alone does not
establish principal authority. This command performs only three GET reads and
does not write the binding or acquire a synchronization lock.
Health sends only transport headers; principal and company binding headers
are added to the company-scoped reads so a rejected principal cannot mask
accepted transport health.

Once an authorized operator has selected an existing valid principal
credential in `HSM_PRINCIPAL_TOKEN`, persist that credential locally with:

```bash
node scripts/sync-br-bv-company-os.mjs --refresh-binding
```

Refresh uses the existing synchronization lock, validates the exact saved
company and `HSM_COMPANY_OS_WORKSPACE_ROOT` (the repository by default), and
replaces only `HSM_PRINCIPAL_TOKEN`. It preserves the company, outbox executor,
unknown keys, comments, line endings and private file mode. Unsafe/symlinked
files, concurrent edits, redirects, failed authentication and workspace
mismatches refuse the write. `HSM_BR_BV_BINDING_FILE` selects another existing
private binding. Binding maintenance cannot be combined with watch/sync options.

A rejected credential cannot renew itself. An authenticated owner/admin must
use the supported Governance issuance path:
`POST /api/company/companies/<bound-company>/work-packages/principal-tokens`,
with the existing transport bearer, valid issuing principal token and exact
`x-hsm-principal-company-id` header. The request names the existing intended
principal, authenticated actor and bounded `expires_in_hours`; server role,
delegation and member-reserved authority checks remain authoritative. Handle
the returned show-once credential through protected local input, then select
it for the check/refresh commands. Neither maintenance command issues tokens,
changes grants, rebinds a company, or changes the outbox executor secret. A
successful principal check does not verify outbox executor admission or scopes.

## Close with evidence

Before closure:

1. Read the bead's acceptance criteria and dependencies.
2. Run only the checks relevant to the affected layers.
3. Record required suite, review, capacity, drift, or claim-integrity evidence
   with `scripts/beads-verification-gates.mjs`.
4. Re-read the bead and latest gate verdicts.
5. Close the explicit bead through `br-governed.mjs` with an accurate reason.

Do not use force or bypass flags merely to turn a red gate green. A failing
check remains failing evidence until the underlying condition changes.

For corrected doctor/ranking diagnostics, use:

```bash
node scripts/verify-beads-ranking-consistency.mjs
```
