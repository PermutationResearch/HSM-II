# Read-only review: explicit legacy493 compatibility proposal

Reviewed README, profile composition/provenance, locked public migration paths, proposed tests, release verifier/Docker wiring and actual canonical backfill SQL. No source/index changes, patch application, database/Cargo invocation, credentials, or publication. Existing frozen candidate is untouched.

## P1: backfill CHECK constraints can reject valid legacy desktop assignments

The exact preserved desktop migration at `migration_profiles/legacy493/20261013010000__desktop_agent_assignment_scope.sql` accepts active, non-redelegable human_desktop_agent roots carrying `company_os:assignments` and its issuer creates a delegation for both tasks and assignments. The backfill manifest includes canonical `20261007150000__agent_app_sessions.sql`, whose replacement company_delegations_active_identity_chk accepts that grant_source only with `company_os:tasks` (candidate lines64–65). PostgreSQL ADD CONSTRAINT validates existing rows immediately. A valid active assignments row from the 493 schema therefore blocks that historical backfill before the compatible final 20261013020100 desktop forward migration can run. The later CRM080300 backfill repeats the narrower shape.

This is a concrete conditional failure for preserved data, not a claim about actual operating rows; no operating DB was inspected. Current positive tests preserve an unrelated fixture table and baseline checksums, so they miss this domain transition. The proposed public apply is per-migration, and serve refusal until completion cannot prevent constraint validation failure while upgrading.

Required gate before accepting the profile: replay exact493, use its device-authorized desktop issuer/public fixtures to create a valid active assignments delegation, verify baseline liveness, then call selected-profile public apply with legitimate fixture publication. Capture failure at71500 as red. A coherent reviewed compatibility change must preserve that row, IDs, tasks+assignments authority and revocation, and pass full upgrade/resume. Keep canonical SQL and applied493 checksums immutable; do not silently suspend/delete/regrant the row to make replay pass. If a compatible profile needs separately reviewed profile-local forward SQL/composition rather than canonical historical backfills, review and pin that explicit contract. The documented canonical-shadow/data-transfer alternative remains valid if compatibility cannot be preserved.

## Test-plan correction: refusal versus applied receipts

`proof/required-data-gates.json` currently asks revoked/expired human/device/delegation mutations to fail “with no receipt.” Clarify this to no applied mutation/effect receipt, with the established authenticated refusal evidence retained where the public contract requires it; an unauthenticated rejection may have a different evidence boundary. A blanket no-receipt assertion could certify loss of governed refusal evidence.

## Remaining bounded gates

- All five original input pins currently match the frozen candidate (see JSON below), but recheck when creating a new isolated proposal candidate. The ordinary integration workflow/history rule remains unchanged.
- Compile SQLx connection detachment/locking/public execution paths through the owned queue after the active application acceptance run ends. Rustfmt is not API/type/lifetime evidence.
- Add the missing public startup ownership-cutover test with NOINHERIT migration login and poisoned/unknown ledger. Prove refusal before ownership DDL, and cancellation/error releases the session lock and closes owned connection.
- Pure validate_ledger tests cover every allowed prefix, while the real SQL resume test executes only the first3 pending backfills. Exercise actual resumable prefixes around all constraint/authority rewrites, particularly71500,80300,120100,20100 and erasure20200, with real domain data. Compare function definitions, grants/owners, IDs and receipts at complete serving state.
- Publication verifier tests must run in an owned Git fixture; production profile remains unpublished and must refuse. Docker now verifies both canonical and legacy inputs for every release build; include an ordinary canonical release build in validation so this wiring does not accidentally block canonical-only deployments.
- Canonical AUTO_MIGRATE=0 now requires the separate migration lane for full ledger verification. Exercise the intended deployed five-login configuration and explicit missing-lane rejection; do not introduce runtime credential fallback.
- Keep exact493 checksum validation, failed-row rejection, selected-profile serving completeness and strict prefix rules. Test correct release ancestry and byte equality, missing/changed descriptor rows, and later canonical simple appends. No ordinary checksum override/allowlist is a compatibility solution.

## Current original input pins

```json
{
  "crates/company-os-core/src/database.rs": true,
  "crates/company-os-core/src/migration_provenance.rs": true,
  "crates/company-os-core/src/lib.rs": true,
  "crates/company-os-core/build.rs": true,
  "infrastructure/docker/Dockerfile": true
}
```

No new execution/test claims are made by this review.

## Bounded profile-only copy solution (reviewed, unapplied)

Known not-applied versions71500 and80300 are in canonical-backfills.tsv, absent from both exact493 baseline shards. A compatible named profile may replace their migration entries with separately pinned profile-only SQL, while preserving canonical source files and all493 applied checksums. The replacement copies must preserve every table, issuer, refresh-purpose, lapse trigger, privilege and runtime capability effect outside the narrow desktop compatibility hunks. Do not wholesale skip these backfills.

Exact locations in frozen canonical source:

- `migrations/20261007150000__agent_app_sessions.sql:28` drops/re-adds the shared identity CHECK; lines64–65 require human_desktop_agent scope tasks only. The profile copy should admit tasks+assignments for this desktop grant_source, keeping CLI and agent-app branches unchanged.
- `migrations/20261008030000__human_crm_capture_agent_exchange.sql:31` drops/re-adds the CHECK; lines67–68 repeat desktop tasks-only. Lines71–72 keep CRM tasks-only.
- The same80300 file line86 replaces company_human_desktop_delegation_root_is_live; lines102–107 already distinguish worker adapters/names/grant sources; line134 limits every family to tasks. A compatible copy must retain owner/admin/live identity/device/device-authorization/tenant/worker checks and admit assignments only for the desktop source+zeron-desktop family; CRM remains tasks-only. Fixing CHECK alone otherwise silently loses assignment liveness between prefixes. Its lapse routine at142 already applies to both family IDs without narrowing action_scope; preserve that behavior.
- Preserved profile desktop10000 common root line110 accepts tasks+assignments; original profile CHECK line59 has the same desktop scope set, and the issuer desktop_scopes constant creates both grants. Canonical desktop forward20100 supplies the final common family-aware contract.

Publication/composition adjustments required for such copies: add an explicit version->canonical-original checksum->profile override path/checksum descriptor, reject duplicates/unlisted replacements, embed its pin, and include both exact inputs and descriptor in development/production attestation. resolve() must continue proving immutable canonical inputs against their existing descriptors, then replace only those two not-applied profile migration entries and validate resulting ledger checksums against profile-specific bytes. A default canonical build/ledger must remain incompatible with those overridden version rows; profile selection is explicit, never a checksum allowlist. Update pure prefix/profile tests and public SQLx tests to include override byte/descriptor changes. No applied-version renumber or ordinary integration migrationDelta exception is justified.

## Exact493 schema-effect inventory

Read all493 descriptor-selected SQL files (using the preserved desktop source for10000) and indexed CREATE TABLE/FUNCTION definitions. This is source evidence; no live schema was read.

Absent from exact493: host_agent_app_auth_exchanges; company_human_agent_app_session_issue; company_human_agent_app_sessions_lapse; company_agent_app_code_replay_revoke; company_human_crm_capture_agent_token_issue. These are introduced by71500/80300, so skipping their historical effects breaks canonical OAuth/CRM callers.

Latest baseline definitions: company_cli_bind_refresh_actor and company_cli_authenticate_refresh_token are still020100; company_human_desktop_delegation_root_is_live and company_human_desktop_agent_token_issue are preserved130100; company_human_desktop_agents_lapse remains062100. Other textual agent_app matches in August files are company_agent_append_transition, not OAuth equivalents. The later runtime methods are not already supplied by the recorded493 SQL history.

Required public compatibility test sequence: seed valid baseline desktop task+assignment roots and CLI roots; checkpoint source-specific liveness before/after71500 override and80300 override; issue new OAuth and CRM grants afterward; prove other-company/refreshed/revoked/expired/member roots remain refused; finish all migrations and compare final effective definitions/privileges to canonical541 with desktop semantics preserved. Resume each of those real committed prefixes, not only the first3 pending SQL files. Immutable ledger byte preservation and retained authority/data/receipt IDs are separate assertions.
