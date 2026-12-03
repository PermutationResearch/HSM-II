# Legacy operating-history reconciliation: recovered proposal

Status: **UNAPPLIED**. The original 16-path packet is recovered exactly, with
SHA-256 `5ebd79cb2b9ea8d12bb1b1ac7b829b3fb0f154323f2776263dc75a7ed73cb648`
and 160,135 bytes. The recovered files and the amendment are artifacts only.
No production source, canonical candidate, Git index, database, or release was
changed. No compiler or database checks ran in this recovery.

The recorded legacy baseline contains 493 immutable migration rows. Its
`20261013010000` means desktop assignment scope; canonical uses that same version
for company erasure. Forty-four missing canonical versions precede the collision,
and four reviewed missing versions follow it. The canonical candidate now adds
Human authority lookup at `20261013020300`. A compatible selected profile would
therefore contain **543** entries, with **50** pending after the recorded493.
These are artifact comparisons, not observations of the current operating DB.

The ordinary canonical migrator must never be trial-started against this history.
SQLx can apply missing older migrations before finding the later checksum
collision. `AUTO_MIGRATE=0` alone does not certify checksum compatibility.

## Packet integrity

- `legacy493-proposal.patch`, `original/`, and `proposed/`: exact historical
  implementation packet; the patch hash matches its historical record.
- `history/`: inert command/output records used for literal recovery. They are
  evidence, **not instructions to execute**.
- `README-historical.md`, `review-historical.md`: historical proposal and P1 review.
- `amendment/`: three bounded SQL changes in two profile-only copies, plus an
  explicit original/override checksum registry. This amendment is **not wired
  into Rust profile resolution or release attestation** yet.
- `proof/recovery-static.json`: freshly run integrity/composition check only.
- `fixtures/required-data-gates.json`: concrete required transition scenarios;
  public test implementation and execution remain outstanding.

Run the read-only check from this repository:

```sh
python3 tasks/session-integration-recovery-01a134ae/legacy-profile/verify-static.py
```

It checks the original packet hash, five baseline source pins, all493 filename/
checksum pairs, 48 backfill descriptors, the new203 append, two known-unapplied
replacements, and exact preservation outside the three reviewed SQL hunks.
It does not verify compilation, SQL execution, application behavior, publication,
or operating data.

## Required minimal compatibility repair

The original proposal cannot pass a data-bearing upgrade unchanged. Historical
backfills71500 and80300 replace the delegation CHECK with desktop Tasks-only.
A valid existing desktop Assignments row then fails CHECK validation before the
final20100 migration can restore compatibility.80300 also rewrites desktop root
liveness to Tasks-only. Skipping these migrations loses real OAuth/CRM effects.

The amendment retains their original version numbers only in the explicitly
selected legacy profile, because both versions are absent from the exact493
baseline. It widens the desktop grant-source CHECK to Tasks+Assignments in each
copy, and makes80300 liveness accept Assignments only for the paired
`human_desktop_agent`/`zeron-desktop` family. CRM remains Tasks-only. All other
issuer, identity/device, role, tenant, expiry, lapse, table, and privilege bytes
are unchanged. Canonical files and all already-applied493 SQL remain immutable.

Before applying this proposal in another isolated candidate:

1. Recheck all recovered source pins. Add a pinned override registry parser to
   the proposed profile resolver. Require exactly71500/80300, no duplicate or
   unlisted override, and no override of an applied493 version. Prove the
   canonical original checksums first, then use the independently pinned profile
   SQL bytes for those two migration objects and selected-profile ledger checks.
2. Attest **both** originals and overrides plus registry in development and
   build-embedded release manifests. The ordinary canonical manifest remains
   canonical. Update the explicit source-list verifier and its tests; merely
   adding files to Docker COPY is insufficient. Reject modified registry,
   original/override mismatches, unknown replacement paths, and wrong ancestry.
3. Retain erasure at profile-only20202 and Human authority lookup at canonical203.
   Never renumber either after application. Compare final functions, grants,
   owners, tenant behavior, and Human approval access with the tested canonical
   candidate. The final raw function-body comparison must name the intentional
   desktop compatibility difference instead of accepting arbitrary differences.
4. Keep complete, checksum-aware ledger preflight and SQLx execution under the
   same session advisory lock, including existing ownership-cutover bootstrap.
   Test NOINHERIT roles, poisoned ledger, cancellation/connection close, and
   complete serving state. The proposed canonical AUTO_MIGRATE=0 path newly
   requires a migration lane; test deployed callers and missing-lane refusal.
   Do not replace it with a runtime-credential fallback.
5. Run the exact public regression and data gates below, normal scoped hooks,
   drift/doctor, and production build through the shared compiler queue. Publish
   the reviewed named profile only after receipts match its committed tree.

## Runnable development verification sequence

Create a new isolated candidate from the final integration commit; do not modify
its already-tested candidate. Apply the reviewed original packet and completed
amendment there only after `git apply --check` and current input-pin review.

The recovered Rust tests are in
`proposed/crates/company-os-core/src/migration_history/tests.rs`, and the release
verifier tests are in `proposed/infrastructure/docker/verify-legacy493-release.test.mjs`.
They were never compiled or run. The positive upgrade tests deliberately need a
real owned fixture publication; they should refuse until that fixture exists.
The network seam may point the verifier to an owned Git repository, but its
ancestry and byte equality checks must still run. Fixture publication is not
real release publication.

After the completed patch is applied only to that new candidate:

```sh
bash scripts/check-before-commit.sh <explicit reviewed patch paths>
node --test infrastructure/docker/verify-legacy493-release.test.mjs
bash scripts/cargo-reliable.sh check -p company-os-core
bash scripts/cargo-reliable.sh test -p company-os-core migration_history
bash scripts/cargo-reliable.sh build --locked --bin hsm_console
bash scripts/agent-red-squigglies.sh
node scripts/shared-tree-doctor.mjs --attribute
```

Replace the angle-bracket path placeholder with the explicit owned files.
Provision generated PostgreSQL with pgvector and the five distinct capability
logins through the integration fixture. Give tests only generated URLs/owned
source publication. The existing generic runner rejects older additions by
design; add a separately named, pinned profile rehearsal runner rather than
weakening `migrationDelta` or exposing an allowlist bypass.

Required red/green evidence:

- Exact493 plus valid public-issued desktop Assignments row + original71500
  must fail at its CHECK. The compatible copy must preserve the row and authority.
- Original80300 liveness must reject that valid assignment after its constraint
  is made compatible; the bounded80300 copy must retain liveness and CRM limits.
- Remove locked canonical history preflight in an owned fixture: real493 must
  detect committed backfills before collision. Restore it: refusal occurs before
  any DDL/ledger or ownership change.
- Missing or poisoned history through public startup must refuse before ownership
  transfer; tests must own/join connections and prove the session lock releases.

The existing independent-payload-table test does not cover these authority
transitions. Use the data scenario matrix in `fixtures/required-data-gates.json`;
exercise actual committed prefixes, not only the first three pending migrations.
Fresh canonical, fresh selected profile, upgraded493, and idempotent resumed
profile must each run their public application gates with correct roles.

## Operating rollout, after the development gates

First review a concrete request naming database/release identity, secure **internal**
backup/clone location, responsible operator, maintenance window, rollback target,
exact-input restore approval and idempotency key. Cache/LaCie authorization does
not authorize operating data. This packet does not authorize a backup or restore.

With approved identities, capture the complete live ledger and five-role graph
read-only into a protected receipt. Match every successful row, filename,
checksum and release identity; abort on unknown, changed, failed, or missing rows.
A live count of493 is insufficient. If the live history already contains one of
these override versions with canonical bytes, this named profile is invalid;
do not overwrite its ledger.

Use the existing `scripts/company_os_backup.sh` with explicit source/output and
`scripts/company_os_restore.sh` with explicit empty clone target, the real
ledger-issued exact-input approval and caller idempotency key. Never fabricate
approval rows or treat a shell `--yes` as approval. Verify backup permissions,
role restoration and data equality, then upgrade the clone using the published
named profile and run all domain/runtime gates. Preserve secret-free receipts.

Only then review the actual maintenance cutover: stop/join operating writers,
final backup and restore proof, retain the complete previous API/native/Console
artifacts and secure data rollback, apply the selected published profile once,
verify all543 expected rows/checksums, start only its paired app, and run real
public acceptance. On failure keep writers stopped and execute the reviewed
restore plus previous artifact/environment plan; an old binary pointed at an
advanced DB is not rollback.

If exact history, authority preservation, restore or publication cannot be
proved, use the separately reviewed canonical-shadow/data-transfer cutover.
No applied checksum edit or generic version exception is an acceptable fallback.
