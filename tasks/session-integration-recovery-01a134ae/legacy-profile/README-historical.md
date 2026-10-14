# Explicit legacy493 compatibility proposal

Status: reviewable implementation patch, isolated and not applied. No Cargo,
PostgreSQL connection, database mutation, publication, operating backup, or
promotion was performed. The active candidate, source checkout, and index remain
unchanged by this proposal. Rustfmt and syntax checks are preparation evidence;
they do not establish compilation or application integration.

## Proposed behavior

`HSM_COMPANY_OS_MIGRATION_PROFILE` defaults to `canonical`; the sole alternate is
`legacy493-v1`. Unsupported values refuse startup. Canonical SQL files retain
all existing versions and bytes.

The alternate preserves every version/checksum of the exact recorded 493-row
history, including desktop assignment SQL at `20261013010000`. Two TSV shards
carry the complete immutable baseline and a fixed aggregate SHA-384 pin. A
separately pinned descriptor records the 48 missing canonical versions. The
alternate includes those files at their original versions, and copies the
canonical erasure SQL verbatim into a profile-only `20261013020200` forward
migration. Its inspected size is 542 entries for canonical 541. Counts derive
from the embedded set; a later published simple canonical append after 20200
joins the profile, while changes/removals of reviewed SQL, additions at/below
20200, duplicate versions, and unfamiliar filename conventions refuse. This is
not a generic history exception or a changed checksum allowlist.

All public startup/migration paths read every ledger row, including failed rows,
and compare stored checksums before DDL. Wrong, unknown, duplicate, or failed
rows refuse. Legacy upgrade additionally requires all 493 baseline rows plus
only a contiguous sorted prefix of the remaining migrations; serving requires
the entire selected profile. `AUTO_MIGRATE=0` performs the same complete check
and publication verification, requiring the explicit migration capability lane.
No runtime credential fallback is added.

Preflight and migration execution hold the same SQLx session advisory lock on an
owned connection. SQLx runs with its nested locking disabled; its ordinary
missing/version/checksum guards remain enabled. The existing ownership-transfer
bootstrap also takes this lock and checks exact history/publication before its
ownership DDL, then closes its connection. Because the migration login is
NOINHERIT, that read preflight uses the login only when it owns the old ledger;
otherwise it temporarily assumes the provisioned migration capability for reads
and resets before the existing full role/ownership validation. A second locked check precedes actual
migration execution. Failure/cancellation closes the owned connection, releasing
session locks. Search path uses public as the creation namespace with PostgreSQL's
implicit pg_catalog lookup.

## Publication

The default canonical publication classifier is retained. Legacy accepts no
unpublished version allowlist. Production requires a build-embedded manifest
named `legacy493-v1`, with every exact SQL and descriptor checksum. The proposed
Docker verifier fetches the fixed canonical repository, proves release ancestry
against its fetched main, compares source directories byte-for-byte to that
published commit, and emits the named manifest before compilation. Development
checks the canonical origin URL and each compiled input against cached
origin/main; refresh publication evidence deliberately before running it.

The profile is currently unpublished and must fail that gate. An isolated test
fixture may redirect only the verifier's Git network seam to its owned repository;
real ancestry and byte checks still run. Fixture publication is test evidence,
not public release authorization. The canonical integration workflow's immutable
migrationDelta rule must remain intact. Its ordinary 493-to-canonical prepare
will still refuse this mismatch; a separately named profile rehearsal/receipt is
required, not a bypass flag.

## Packet

- `legacy493-proposal.patch`: changes core profile/preflight/startup, release
  attestation, Docker wiring, exact preserved SQL/TSV fixtures, and public tests.
- `original/`: exact copied inputs for the five existing files being patched.
- `proposed/`: reviewable replacement/new file contents.
- `proof/source-files.json`: original input SHA-256 pins.
- `proof/manifest-composition.json`: static baseline/profile composition only.
- `proof/required-data-gates.json`: required domain checks still to implement.
- `proof/human-discovery-parity-comparison.json`: normalized comparison proving
  the pending human-principal discovery body already exists canonically at
  `20261008020000`. This SQL needs no additional 20300 migration. Aliases,
  equivalent search_path syntax, dollar quoting, comments and formatting differ;
  role/tenant checks, refresh-purpose denial, human identity/membership/device
  authorization/epoch predicates, and ambiguity limit agree.

## Next executable development steps

1. After the parent joins current acceptance work, create a new isolated candidate
   from the final integration commit. Compare the five original-input pins before
   applying this patch there with `git apply --check`, then `git apply`. Do not
   modify the frozen candidate or applied migration rows.
2. Review the explicit alternate history contract. Run scoped repository hooks
   through `scripts/check-before-commit.sh` on the patch paths, then compile the
   new core and the production caller with the ordinary owned build queue. Verify
   SQLx API/type/lifetime compatibility; rustfmt alone did not do this.
3. Prepare an owned published-source fixture and private PostgreSQL cluster with
   pgvector and the repository's five capability roles. The new public Rust tests
   replay the exact 493 baseline, prove canonical apply refuses before any
   backfill commits, exercise every allowed prefix, upgrade/resume, preserve
   baseline ledger bytes and independent payload data, and require complete
   serving state. Positive upgrade tests deliberately fail without legitimate
   publication evidence. Run the new Node release-verifier tests from the full
   proposal candidate; only shell/Node syntax was checked here.
4. Establish red/green regression evidence: in that disposable candidate remove
   the locked preflight from public apply, observe the real-493 test detect
   committed backfills before collision, restore it and rerun. Separately remove
   the bootstrap preflight and prove a poisoned history cannot transfer ownership
   through the public startup API. That startup ownership regression still needs
   an actual role fixture/test; it is not covered by the independent-table test.
5. Add the domain fixtures listed in required-data-gates.json and public runtime
   gates for fresh canonical and upgraded legacy profiles. Preserve task/run/
   receipt IDs, desktop/CLI/CRM/agent-app authority, live human/device revocation,
   consent epochs, refresh purpose, tenant isolation and erasure behavior. Compare
   effective function bodies/grants/owners and retained data. A generic payload
   table and schema replay do not prove these contracts. Source review of forward
   10100/10200 found no erasure-outbox dependency, but other replay dependencies
   and overwrites still require the actual baseline/data fixture gates.
6. Publish the reviewed patch through normal commit/pre-push/release procedures
   only after those gates pass. Preserve receipts tied to the exact committed
   tree and selected profile. No publication approval is inferred here.

## Operating rollout remains a separate reviewed action

The operating-upgrade plan is `/private/tmp/company-os-operating-upgrade-plan-01a134ae.md`.
Before attaching, capture the complete live ledger and database/role identity
read-only; all 493 checksums must match, not merely the count or collision row.
Then obtain authorization for an operating-data backup/clone in an approved
secure location and the governed exact-input restore approval. Generated-cache
USB authorization does not cover operating data or credentials. Prove restore,
run the published profile against that clone, test the domain/runtime gates,
and review an explicit maintenance/promotion and rollback plan. No operating
connection, migration, backup, publication, or promotion is authorized by this
proposal packet itself.

On unknown/dirty history, missing baseline, unauthorized prefix or failed data
rehearsal, stop without DDL. The fallback remains a reviewed canonical shadow
and explicit data-transfer cutover; never rewrite SQLx ledger checksums.
