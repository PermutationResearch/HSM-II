# Bound HTTP refusal receipt recovery

Status: proposal only, not applied. The patch changes three production Rust paths:
new `run_capability_actions/refusal.rs`, module/export wiring, and the existing
bound-MCP middleware catcher. Request decisions and returned errors are unchanged.
Rustfmt, Node syntax, and `git apply --check` against the recovered C9 source pass.
No Cargo or GREEN fixture has run after the reboot. The public RED fixture
joined exit 1 against exact recovered tree `12d8121` and the verified `1b6106b6`
binary: fresh 541 migrations passed, all seven requests returned the expected
403/code, and all seven matching receipts were absent. Forged/unissued and wrong
URI tenant receipt sets remained unchanged. Backend exited 0, Console exited
requested 143, private Keychain deletion exited 0, and PostgreSQL cleanup passed;
owned service PIDs and the generated cluster directory were verified absent.
Upgrade was not run because the expected fresh RED stopped the runner. Evidence:
`red-fixture-proof.json`, `red/fresh/refusal-results.json`, and `proposal-proof.json`.

Attribution requires a valid server signature, nondelegable grant, an immutable
`origin=system` issuance receipt matching every claim, and a matching canonical
company/run/task identity. Optional lineage must remain unset when the grant
omits it. The recorder reads identity in its own tenant transaction and rolls it
back before writing evidence. A wrong URI tenant never selects the receipt tenant.

Task-bound refusals use the existing `dispatch_refused` task event recorder.
Taskless refusals use the existing reason-coded `run_capability_action_refused`
governance recorder. Correlation includes reason, HTTP status, run/grant/action
IDs, a bounded HTTP method, and SHA-256 route/tool digests. No raw grant,
signature, credential, command, route, or tool string is recorded by this module.
Receipt errors do not replace the original refusal.

The public fixture covers six taskless cases (wrong method, route, operation,
tool, URI tenant, and settled reuse) plus a genuine publicly created, checked-out,
and admitted task. It reads matching receipts through public HTTP endpoints,
never SQL. Every match must be new and tied to the exact request correlation.
The fixture preserves the original signed payload bytes when minting the
signed-but-unissued test grant, replacing only one `grant_id` UUID. This retains
Rust's canonical field order and number spelling. Incremental outcomes are saved
before forgery setup so setup failures cannot erase earlier observations.

Unsigned, forged, unissued, or contradictory identity cannot append a victim's
tenant/task receipt. The boundary has no trusted tenant context for these cases;
this proposal does not claim generic unattributed receipt coverage for them.
The public tests require unchanged victim receipt sets.

`history/` contains extracted original tool inputs for provenance, not scripts
to execute. `run-fixture.mjs` preserves the recovered operator/device authentication
and owned service/browser/Keychain cleanup, replacing only the acceptance tail.
`probe.mjs` requires the exact recovered candidate, its immutable manifest, and
an explicit private binary. It creates generated private databases using the
canonical PostgreSQL fixture; it never accepts an operating database URL.

Future GREEN runs require the new compiled binary, refreshed manifest, and
Root's serialized fixture slot. RED is meaningful only when all public setup and
forgery cases complete and the final result reports missing matching receipts.
A setup failure or cleanup failure is separate evidence. GREEN requires all
seven matching receipts on both fresh and upgrade databases.
