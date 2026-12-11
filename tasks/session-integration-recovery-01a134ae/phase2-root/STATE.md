# Integration continuation checkpoint

Updated 2026-10-13 21:00 UTC. Goal: combine pending session work, fix failures,
and verify the actual backend, frontend and desktop flows. Preserve the shared
checkout/index and unrelated files.

Phase one is complete: commit `87fe357078e4dde637c627cb5c3c8f1c936a1227`,
local branch `codex/session-integration-20261013`, tested tree
`8176b131ef4c52ed5d58b4250c758bb091fa02d2`. All15 canonical fresh/upgrade
application gates, all11 commit hooks and pre-push checks passed. Independent
candidate and receipts are in `.codex/session-integration-01a134ae`. The branch
was imported without changing primary HEAD/index/files. No remote write or Root
operating rollout occurred.

Phase-two candidate is `.codex/session-integration-legacy493-01a134ae/checkout`,
base87fe, current tested tree `e410d75837f8360091e6b6fe4c9713c785e32448`.
Canonical544 preserves all542 original files plus exact Native UI recovery
13110000 and new history attestation13120000. Legacy545 preserves every493
baseline checksum, permits only the independently pinned already-applied UI
forward for the494 start, and uses four pinned known-unapplied overrides.
The new attestation forward revokes direct ledger privileges from PUBLIC and
all four service roles; only runtime can execute its narrow read function.
Migration owner retains its authority. AUTO_MIGRATE0 supports four lanes;
AUTO_MIGRATE1 still requires a distinct owner lane.

Actual phase-two evidence: two core builds plus four pure history tests;
24 database gates and seven actual Rust runtime invocations passed across
fresh545,493+52,494+51, including retained authority/UI/refresh rows, five-role
ACLs, four-lane serve/refusals, idempotence and owner/runtime SQLx lock cancellation.
Owned PostgreSQL cleanup passed; all jobs joined. Evidence:
`../legacy-profile/proof/phase2-schema-core-verified.json` and
`../legacy-profile/proof/data-verified-e410d758/receipt.json`.

Preserved real failures: old Cargo recipe omitted the new manifest (101),
fixed with explicit build.rs tracking; fresh runtime could read ledger (101),
fixed in the new forward; synthetic test humans reused a globally unique key,
fixed with distinct valid Ed25519 public keys. No historical SQL was rewritten.

Focused review found synchronous Git reads under the SQLx lock for source
installs. Release manifests avoid that path. `human_approval_repair` is preparing
a patch outside the candidate in `../provenance-cancellation-proposal`; Root
requested cancellable bounded async Git, a60s whole verification budget, shared
classification logic, and actual public-startup/PID/lock RED/GREEN. Active
candidate is unchanged. `legacy_rehearsal` is idle pending patch handoff.
Apply reviewed patch only after explicit ownership handoff; re-freeze/rebuild,
prove the source-fallback regression, and rerun data gates. No full phase-two
backend or public app matrix has run yet.

Root prepared `prepare-canonical.mjs`, `build-app.py`, `check-built-app.mjs` here.
The canonical candidate.json currently pins obsolete71604f; preserve it before
regenerating for the final freeze. Build-app requires actual GREEN data receipt
and core state paths as two arguments, uses one job/external target and scratch,
2.5GiB floor/20min deadline, actual Cargo JSON and byte hash, preserves a hardlink,
and never starts PostgreSQL. Then run canonical fresh544 +542 upgrade and all
three legacy full public app gates; legacy app children omit migration credentials.
Console historical build compatibility is verified for all1,088 tracked files,
original exit0/log/BUILD_ID and production hashes. Subsection:
`.codex/session-integration-01a134ae/console-phase2-subsection.json`.
It is an explicit source-projection compatibility proof, not a new Next build.

Root relocated only its inactive historical RED binary (383977616bytes,
SHA1b6106b6ff43b7df55630d2e4bbae5a100c3e38457ededaede1a0b2bbd8dec02)
to its owned external volume with byte verification and original-path symlink;
receipt `.codex/session-integration-01a134ae/historical-backend-relocation.json`.
Latest free space~3.15GiB; generated DB runner requires3GiB starting headroom.
Other chats' compiler/cache activity remains held under prior human priority.

Remote access is now diagnosed and verified: active arnaudbellemare account
cannot see private canonical repository; existing signed-in PermutationResearch
account can. Isolated GH_TOKEN child environment plus Git credential helper
works, without global account/config changes or token output. Actual remote main
is8a0c4463f848b58e1d0f121b44aff34c54bdf73c, exactly the phase-one baseline.
No push/merge occurred. Release verifier requires release commit on published main.
Keep credentials in captured process memory only; never print auth-token output.

Native owner's separate approved C9 installation is operating494 with its sole
UI forward, AUTO_MIGRATE0/empty owner URL. Its matched build+27 private gates
passed; Root did not perform that operating action. Live SVG failed device auth:
current signing key matches zero registered devices. Native chat handles normal
owner Connect; no self-approval/auth writes by Root. Its finite CLI action overlay
passed27 checks; auth recovery overlay is being completed. Exact missing68-line
test was found in87fe, blob646ee40e46ef16f7afea448cca07596f706e386c, at
web/company-console/scripts/device-signin-recovery.test.mjs. Latest native cursor
at Root snapshot: a1206ec2-3c12-401f-a0b7-1c8e67f5a9fd:172.

Direct messaging authorization remains only for the four named chats in task
history. No Root operating backup/clone/restore/migration/cutover authorization
exists. Prepare a concrete tested delivery/PR before asking final release/data
approval. Do not promote private synthetic publication manifests. Native/OMP
live proof is still pending. Primary drift guard passed with three existing
warnings; shared-tree doctor0fatal/3existing untracked migration warnings.
