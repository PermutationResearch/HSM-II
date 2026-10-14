# Pending session integration — 2026-10-13

Run identity: `01a134ae-session-integration-20261013`.

Goal: assemble the pending application deliveries in an isolated candidate,
build the full Rust API and Company Console, and exercise public runtime flows
against fresh and upgraded temporary PostgreSQL databases. Preserve unrelated
shared edits and the operating database.

## Plan and scope

1. Freeze the shared pending source bytes and index provenance; classify already
   integrated, superseded, product, and operational/artifact paths.
2. Preserve cached main history and merge genuine changes three ways against
   their old session base. Add patch-unique elicitation and hook deliveries.
3. Resolve source/migration conflicts, reproduce build/runtime failures, and
   repair the candidate with regression evidence.
4. Run hooks, full product builds, and fail-closed live-flow checks; bind the
   verification receipt to the exact integration tree.

Candidate workspace:
`/Volumes/HSMAuditBuildCache/session-integration-20261013-01a134ae`.

Source base: `0784b69a20e15cae6fe4c7810ce79173123fdbff`.
Integration baseline: cached `origin/main`
`8a0c4463f848b58e1d0f121b44aff34c54bdf73c`.

Remote refresh **failed**: `remote: Repository not found.` / `fatal: repository
'https://github.com/PermutationResearch/HSM-II.git/' not found`. No claim of
current remote publication is made.

## Initial evidence

- Source HEAD is an ancestor of cached main, with 633 commits missing from its
  local base. Local main is an ancestor of cached main, 58 commits behind.
- The 619-path inventory contained 129 byte-identical already integrated paths,
  208 differing paths, and 281 paths absent from cached main, plus the SDK
  submodule's local working edits. An absent path can be an obsolete restoration.
- Cached main has 539 migrations; the source filesystem has 497. Preserve the
  44 baseline migrations missing from the old checkout.
- A read-only migration-owner transaction confirmed the operating database has
  version `20261013010000`, description `desktop agent assignment scope`,
  checksum `04bf2488944be01a08357095e32dea2855ed0a4bd27ef57e2a9d86577c8cadf6e8e5e12a9d23874f625ad6f243c40665`.
  Cached main assigns that same version to `company_erasure_outbox`.
  The operating ledger was not modified. Preserve the applied original;
  private candidate history requires a separate forward change and shared
  rollout requires explicit history reconciliation.
- The outside-agent consent migration was absent from the queried operating
  ledger and is older than the baseline migration head `20261013010200`.
- Sacred-loop tests currently swallow connection errors and return successfully
  without running assertions. Enabled verification must fail closed.
- The Rust console currently loads dotenv despite
  `HSM_COMPANY_OS_IGNORE_ENV_FILES=1`. Repair that boundary before runtime proof.

Patch-unique missing commits, in dependency order:

- `bb59c32f55f81d69dd6c408be5ce6cb935ea5769` — human-only one-shot executor elicitation.
- `7157c5f378a0a8ab09ff3bf2d1a1fe2e39a71d0a` — Console elicitation relay extraction.
- `c3c2586322e2314bc4c8d1dfee4b21c5368ddd53` — safe hook dispatch and rustfmt guidance.
- `552ed2673d98389c23aae4dfd5d25142652bb1a5` — precise hook-skip explanations.

The retired Claude company runner and obsolete authority/WIP snapshot merges
must not be restored wholesale. Shared operational/history/marketing artifacts
are preserved in their source locations and classified in the snapshot manifest.

## Verification state

Integration in progress. Full builds, candidate migration replay, and live app
checks have **not passed yet**. Record executed commands and exact outcomes here
when they run. Evidence from the earlier workflow-fixture tests is not evidence
that this combined application works.

## Candidate verification checkpoint

Active isolated checkout: `/private/tmp/company-os-integration-active-01a134ae`,
branch `codex/session-integration-20261013`. The frozen source snapshot and
classification manifest remain on the external evidence volume.

- All 73 initial text conflicts resolved; missing elicitation and hook
  deliveries applied in their owned scopes.
- SDK dirty files are byte-identical to pinned baseline `a42b737`; isolated SDK
  contract46 operations, Python4 tests, TS checks/build, Node8 tests and examples
  passed. No duplicate SDK commit needed.
- MCP build/tests297 passed; executor185 passed/21 platform skips; Claude28
  passed; desktop-MCP/agent-chat-harness/vendor-cli builds passed.
- Fresh541 migration replay and539-baseline+2-forward upgrade replay passed
  on disposable generated-role PostgreSQL. Receipt:
  `/private/tmp/company-os-pending-schema-proof-01a134ae/schema-proof.json`.
  This is schema-only exploratory evidence; the complete application is not
  verified yet.
- Workflow tests13/13 passed outside the shell sandbox; sandboxed PG tests
  failed initialization with `shmget ... Operation not permitted`.
- Root-owned explicit-path hooks passed for133 files; Console oxlint skipped
  there because no Console paths were passed. Final staged hooks pending.
- Rust full binary build was refused by unchanged disk guard, exit75:
  `759556 KiB free is below1572864 KiB`. Idle cache relocation preserves
  bytes externally and will recheck open files before replacing directories.
- Broader auth/receipt tests exposed9 classification errors after helper
  extraction and stale receipt baselines; repair underway. Provider protocol
  and binding tests timed out in sandbox, not counted as passes.

The operating database, source index and unrelated session work are untouched.
No full backend or production Console build/runtime pass is claimed yet.

## Current verification checkpoint

- Production Console Next16.4.0 webpack build, explicit TypeScript check and
  standalone packaging passed. Full suite:721 passed,16 skipped,0 failed.
  HTTP smoke served the operator login and its CSS successfully. These do not
  replace the combined backend/database/browser acceptance, still pending.
- Completed standalone artifact was copied to the local owned LaCie folder
  and verified byte-for-byte across46,355 paths before reclaiming only that
  generated candidate copy. Archive SHA256:
  `5819514190f60abbe1024d5ea0afb5e058c1b6cd08c0b20806999924a31d745f`.
  Production runtime output remains available through the Console `.next`
  symlink into the candidate Git artifact directory.
- Provider readiness10/10, private runtime guard5/5, architecture/inventory17/17,
  and papercut7/7 tests passed. Enabled sacred-loop connection failures now
  fail closed; its compiled regression remains pending the Rust build.
- Authority inventory reports574 routes,0 errors,0 unknown helpers and0
  guard-only claims. Receipt inventory covers326/326 mutations. Final combined
  inventory regression suite is being completed separately.
- Two genuinely idle generated Rust caches were archived and fully verified
  before reclaiming their source copies. Other chats' active build caches and
  source files were preserved. Temporary free-space guard remains1572864KiB.
- First backend build retry was stopped by the unchanged watchdog, exit75:
  `1487300 KiB free is below1572864 KiB`. A new full-feature retry uses the
  preserved completed cache, global dev debug0, incremental disabled, one job,
  and a private candidate executable output. No full backend pass is claimed.
- Public full-stack acceptance runner is prepared: isolated Keychain, generated
  five-role DB credentials, normal operator sign-in, signed desktop and CRM
  exchange, task write/read, authority refusals, rendered UI and backend restart.
  It has not yet run against the compiled combined backend.

The original operating ledger collision still requires separately reviewed
history reconciliation before rollout. No operating database mutation, remote
push or production promotion occurred in this integration.

## Verification deadline repair

Full-feature compilation on the external cache exceeded the original ten-minute
acceptance deadline. Checks now accept an explicit integer `timeout_ms` from1000
to3600000, defaulting to600000. The private backend build gate uses3600000.
The complete workflow suite passed15/15. Invalid deadlines were proven red before
validation; a real private-cluster test falsely passed without enforcement, then
passed with enforcement while verifying cluster cleanup. Changed-path hooks
passed their applicable checks; unrelated language hooks were skipped.

Frozen tree after this workflow-only repair:
`1a95a2e81741dfa96863e3495b8a24bcce2974db`. Application source remained unchanged.
Backend compilation and compiled broker checks remain pending.

## Frozen delivery preservation and remaining runtime gate

The exact candidate manifest assertion passed for tree
`1a95a2e81741dfa96863e3495b8a24bcce2974db` with283 staged paths. The current
patch, manifest, acceptance configuration and deadline test/hook logs were
copied and byte-verified into
`/Volumes/LaCie/company-os-session-integration-20261013-01a134ae/delivery-1a95a2e8-pending-runtime`.
The receipt explicitly says backend and runtime are pending.

The installed candidate pre-commit dispatcher ran successfully: all11 hooks
passed; its supplemental complexity signal reported15 warnings and0 errors.
Log: `/private/tmp/company-os-integration-dispatched-hooks-01a134ae.log`.
Auth/receipt regression tests finished57/57 with0 skips; the inventory result
has0 errors and326/326 mutation receipt coverage. The production backend build
has completed SQLx-core and is compiling SQLx PostgreSQL support. Samples
show normal Cargo waiting and very low compiler CPU; the external APFS cache
is backed by USB/ExFAT, so storage latency is the leading explanation rather
than proven attribution. No scheduling or security settings were changed.

Combined fresh/upgrade backend/database/rendered-browser acceptance and compiled
broker/sacred-loop checks remain pending. Do not claim full app success yet.

## Reversible local build inputs and executable output

Verified104 dependency inputs (103,480,407 bytes) now resolve to local copies;
all external originals/inodes/mtime/mode are retained with rollback receipts at
`/private/tmp/company-os-hot-metadata-01a134ae`. Initial SQLx-core compilation
completed; only the owned wrapper was stopped/joined143 before restart.
The new wrapper uses the same guarded cache/profile and direct executable output
`/Volumes/CompanyOSArtifacts01a134ae/hsm_console`; acceptance configuration uses
that path as well. The candidate staged tree is unchanged.

An owned768MiB RAMdisk (/dev/disk11, verified ram://1572864) protects the system
free-space reserve. Original `.git/integration-artifacts` remains unchanged.
Its2958 entries/51,803,951regular bytes were copied/verified in RAM and in
`/Volumes/LaCie/company-os-session-integration-20261013-01a134ae/artifacts-pre-ram-20261013T090011/integration-artifacts.tar`
(SHA2569a416d60fbbfd7b78476f9b5a7e5241535073be0a4cd658e3e48474ef9d5c534).
Automatic review rejected swapping/removing the existing directory; the safer
completed alternative preserves it and directs only new output to RAM.

After all users join, persist fresh RAM output with
`PYTHONDONTWRITEBYTECODE=1 /usr/bin/python3 /private/tmp/company-os-artifact-ram-01a134ae/persist.py`.
Do not unmount either owned RAMdisk or roll back dependency links while builds
or runtime acceptance still use them. Fresh backend output and runtime proof
are still pending; no full app success claim is supported yet.

## System-disk guard stopped both integration builds

The restarted backend build joined exit75 during dependency preparation:
`1560024 KiB free is below1572864 KiB`. The queued helper then acquired its
slot and joined75: `1555488 KiB free is below1572864 KiB`. No compiled backend
or helper success is claimed. No executable or helper `.d` exists at the expected
fresh paths. New output was already on RAM; a separate active native UI test
build continues using its own internal target. Other-chat processes are untouched.

Five compressed generated build backups owned by the active chat
“Test Zeron desktop SVG visuals” were inventoried:645,317,896bytes, with SHA256
proof at `/private/tmp/zeron-backup-relocation-review-01a134ae.json`. Automatic
review previously rejected their transfer to LaCie because authorization to
copy proprietary build artifacts was not established. Specific human approval
was requested to move only these five backups, verify copies, retain original
path links and coordinate that chat. Nothing has moved. This approval is pending;
no expired question is treated as consent. Compiled checks/runtime remain pending.

## Human-approved priority and resumed full gate

The user explicitly approved prioritizing this integration by stopping competing
compiler jobs while preserving files/caches, and moving the five reviewed build
backups to LaCie with original-path links plus Zeron chat coordination. At the
new preflight no compiler jobs were active, so none was stopped. The owning
chat had already disposed three obsolete archives (its14:09UTC JSON receipts
retain hashes); this integration did not remove those files or claim to move
them. The remaining two backups,total238,305,199bytes, were copied to the owned
LaCie folder, SHA256-verified, and original paths atomically replaced by verified
links. Receipt:
`/Volumes/LaCie/company-os-session-integration-20261013-01a134ae/approved-zeron-build-backups/receipt.json`.
The authorized coordination messages asked the owning chat to hold new builds.

Candidate manifest/tree assertion passed again. Full workflow verification has
resumed (session4033), with fresh schema replay passed and the full backend build
running before fresh/upgrade public runtime checks. The helper is queued behind
its verified backend holder20869. Disk headroom is now about2.9GiB; the same
1.5GiB guard remains in force. Full backend/runtime success is still pending.

## Sole compiler still exceeded system reserve

The first human-prioritized full workflow passed fresh migration replay and
reached combined library compilation, then the backend guard stopped at
1,009,208KiB free; the queued helper stopped at1,042,412KiB. Both joined75.
Captured compiler output has warnings and no compiler error; this does not
establish a completed Rust build. Runtime was not run. Private cluster cleanup
passed, and no owned compiler remains active. Receipt/logs:
`/private/tmp/company-os-integration-verification-01a134ae/verification.json`
and `logs-1791906563940-b001b2dd/07.log`.

After cleanup about1GiB was recovered; measured swap was10,752MiB total,
9,199MiB used. External artifact output alone did not preserve enough system
reserve. Build argv now sets task-owned external compiler scratch:
`TMPDIR=/Volumes/HSMAuditBuildCache/session-integration-20261013-01a134ae/compiler-tmp`.
No compiler profile/guard/source/tree change was made. Another same-headroom
retry is deferred until materially more reserve is verified. The Zeron owner
has separate actual human approval for its generated Rust cache on LaCie;
coordination requested selected idle-file relocation with hashes/recoverable
copies, leaving credentials/history/operating DB on the Mac.

## OpenUI delivery ported and verified

Explicit C8 delivery1db769ddee1d1dccc07702bee44f9ba9cdcbdaff was ported narrowly
onto newer canonical sources. Only integration server-entry, its public tests
and regenerated server compiler changed. The three console-library backfills
were excluded because current code retains newer replay/title/inert-compile
behavior. Console source/browser assets remain byte-identical; no Next rebuild
was needed. Two public regressions failed before the fix;19 packaged dispatch
tests passed afterward. Full package now passes40/40,0skips: the real native
bridge source was copied into an ignored independent reference fixture, SHA256
910f888836bcec5cea4af1e9f3034cd6e83d378655a8505f8cebb5911e1b64ed, matching native
HEAD154fd57be053111c59d7f13568e1f2fd4b74d2f6 at that clean file. This is source
bridge evidence, not a completed native-build/live-UI claim.

Frozen staged tree nowd01395565ea6182a9bc4425ee5beabb710f6d480,286paths. Manifest
assertion passed; C8 is recorded as a focused supplemental port, not a full
cherry-pick. Full staged hook wrapper passed all11 hooks. Runtime/full backend
remain pending. Root embeds the generated server compiler, so the next binary
must be freshly built against this tree. No source/index of other chats changed.

## External-scratch full gate resumed with measured reserve

The native owner completed additional human-approved, hash/metadata-verified
idle build-cache relocations and retained original-path links. Actual container
availability stabilized at5,434,728KiB before retry, materially above the prior
2.9GiB attempt; swap9728MiB allocated/8961.44MiB used. Another competing native
pi_rpc test restarted; verified Cargo process group30302 was terminated under
the explicit human compiler-priority instruction, preserving its files/cache.

Current full gate session89026 verifies frozen d0139556/286paths, with fresh541
migrations passed and full default-feature library compilation active. External
TMPDIR is now actually used. Simultaneous Data/VM/swap/RSS/scratch samples are
recorded in /private/tmp/company-os-resource-external-tmp-01a134ae.jsonl; no
guard/profile/features were weakened. Full backend/runtime success remains
pending. Zeron owner continues its heavy build hold.

## Fresh executable integrity caught despite Cargo exit0

The external-TMPDIR d013 run completed full default-feature library compilation
and Cargo exit0 in8m45s, but linker stripping warned rust-objcopy LLVM IO
No space left on device. The768MiB owned RAM volume could not accommodate the
transient linked/stripping output; its adapted hsm_console-125c51c43d1b2554 was
only3,136bytes, and the requested unadapted executable path did not exist.
Runtime refused beforelaunch; owned PGcleanup passed. Cargo0 is command-level
evidence only, not a usable backend proof. Failed receipt preserved as
verification-external-tmp-invalid-ram-output.json.

Corrective configuration uses normal Cargo build output on the large external
APFS target, leaving compiler TMPDIR external and preserving the previous
364,550,336byte cached executable through a verified original-inode hard link
with metadata receipt. No stale executable was copied as a fresh result.

## C3 worker MCP auth delivery and expanded public acceptance

Exact commitd2d4c2092158d7e7ee9ef007effb9b395119dbd5 was ported only into
auth-files.ts/auth-files.test.ts; remaining signed default grant and broker
semantics already exist in newer shared modules. Both public regressions failed
against oldloader (human substitution and missing refusal) thenpassed. Focused
MCP10/10 and full299/299,0skips passed, with build/types/drift and all11staged
hooks passed. Initial fullMCP sandbox run failed20localhost EPERM cases; the
approved private-HOME/socket rerun passed299. No operatingcredential/provider
was used. Proof /private/tmp/company-os-c3-integrated-proof-01a134ae.json and
company-os-c3-full-mcp-proof-01a134ae.json.

Public runtime now adds generated-key verified worker runadmission+renewal,
2signed/settled Papercut captures plus dedup/historyactor/runreadback, and
OpenUIcompile/publish/save/replay/read plus persistence afterbackendrestart.
All remain pending actualruntimeexecution. Newfrozen tree
15210a2e209ace7f5a96c390706bc7256e02962e,289paths, manifestassertionpassed.
Normal-output fullgate resumed session83024. Its sampled Cargo wait is cache
fingerprint filesystemreads; separate chat copies the active target at
/Volumes/HSMAuditBuildCache/papercut-round3-root-01a13495. Restarted verified
competing compiler group17145 wasterminated underhumanpriorityinstruction,
files/cache preserved. Direct Review all papercuts coordinationapprovalpending;
no copy process wasterminated. Runtime/fullapp and493historyupgrade remainpending.

## Valid normal backend and latest source freeze

The normal external-output full default build completed Cargo0 and produced a
383,929,408-byte ARM64 executable, SHA256
74bd7fc2e84ea3043f6b7b9279bb418b2e840264ae5cff29f2bce96944fcea1f.
Its verified recoverable hardlink is kept outside disposable candidate paths.
Actual operator/device/worker admission and signed renewal passed; Papercut
capture then failed403 run_capability_http_scope. The failed private receipt
and cleanup are preserved; this was not full application acceptance.

The correction binds ordinary signed task MCP tools to exact methods/routes,
retains Tools admission for dispatch/discovery, and accepts an out-of-ceiling
human approval only through its exact consumed approval-to-receipt DB link.
Live company, principal, run, grant and unsettled receipt checks remain.
Its compiled positive/negative and human-one-shot probes remain pending.

Latest Round3 frozen owner packet was reconciled as focused ports, retaining
newer canonical parser/reexports. Keygen/binding maintenance46/46passed with
meaningful18-failure pre-fix regression. Inventory focused11/11passed and7new
split checks failed before the fix; full suite pending. Public task projection
RED reproduced10failed/22passed HTTP assertions before its focused fix;
private cleanup passed. Canonical migration history remains541; pending old
human-discovery SQL is already semantically represented at20261008020000.

Command runner genuinely built27,870,688-byte ARM64 executable. Exact desktop
binding rerun passed1/1 after an earlier startup timeout; cause unproven.
Full provider broker matrix passed with owned processes joined. Sacred-loop
compiled fail-closed regression remains pending, and no native GUI proof is
claimed.

Current frozen tree189918f0beeef8661e57639a601e6dd45911fc45 has294paths.
All11 staged wrapper hooks passed; TypeScript drift passed889files/12configs
with2reported convention/generated warnings; doctor0fatal/1existing workflow
warning. Native bounded compiler slot canceled/joined at17:35UTC preserving
cache/source. Sole full backend and fresh541/canonical539+2 public app gate
now runs against this exact freeze. Operating493 history remains incompatible
with canonical version10000; no operating migration/backup/rollout occurred.

Preflight: finish real app build and fresh/upgrade public checks; preserve caches
under sole compiler slot, test exact consumed one-shot and forged-approval
refusal, and rehearse private history before operating rollout. Abort if source
changes or a probe targets operating data. Direct coordination with all three
named integration chats is now human-authorized; their heavy holds remain.

## Actual combined application gate passed

Full default backend Cargo passed9m46s and produced a valid383,977,616-byte ARM64
executable, SHA2561b6106b6ff43b7df55630d2e4bbae5a100c3e38457ededaede1a0b2bbd8dec02,
preserved at external verified-backend-189918/hsm_console with tree/hash receipt.
Original compiled tree189918; only uncompiled inventory test and browser harness
changed afterward. Exact diff guard plus executable bytes/inode/nsmtime checks
prove the reuse; no cached old binary is claimed as a new compilation.

Task label failure reproduced (wrapped label exact0 vssemanticcombobox1), joined
sign-in promises repaired, and actual NextrequestedSIGTERM143 shutdown initially
failed. Diagnostic run proved allmainassertions passed, bothbackendsexited0,
Keychain deletion0, andonlyNext143 failed. Correction accepts143 only when this
runner requestedSIGTERM; unexpected exits/SIGKILL still fail. All failures and
exact cleanup receipts retained. One unhandled sign-in waiter left an owned
privateKeychain/work; explicit cleanup finished after privatechildrenabsence
wasverified; operatingbackend/Next remained untouched.

Final frozen tree12d8121078becb24ecff92632f782b558e871ed6 passed full application
integration:15gates, actualfresh541 andcanonical539+2upgrade, operatorform,
signeddevice, desktopTasks+Assignments/CRMTasks authority, anonymous/tenant
refusals, workeradmission+signedrenewal,2signedsettledPapercutcaptures/dedup/
canonicalactor+runhistory,3signedreads, method/route/tool/tenant/settledrefusals,
OpenUIcompile/publish/save/replays+read, renderedworkspace, backendrestart
persistence, andallownedcleanup. Receipt verification-12d812-full-app-passed.json.
Productionpromoted=false; no native GUI/provider/stdio proof implied.

Inventoryfullsuite62/63 passed; soleobsoleteSQLdefinitionfixture corrected to
latest20260810178000. Correctedcase passed in finalcandidate, baselineCLI0 and
weakenedlatestlockCLI1. Production scanner/config unchanged. Exact oldfullresult
andisolated/candidatecorrection outcomes retained, not mislabeled fullrerun.

Nativecompatible494 C9+UI buildslot was released separately; that build stopped
ENOSPC101, source/completedoutputs preserved. Copy-onlyownedcache recovery
through18:08UTC released. Operatingcanonical541reconciliation remainsseparate;
legacyproposalreview found validactiveAssignments would fail older071500/080300
constraint/liveness backfills, requiring pinnedprofile-onlycopies forknown
not-appliedSQL whileimmutable493/canonicalbytes remainuntouched. No profile
applied/published andnooperatingmigration occurred.

Remaining publiconeShot compatibility andtaskprojection32assertionGREEN probes
are serialized. To avoid internaldiskexhaustion, anexactfixture-only copy of the
provenPGmodule changes solelythegeneratedworkparent to anowned700UID501external
APFSfolder,75byteUNIXsocketpath, allroles/URL/cleanup guardsunchanged. Synthetic
private data only; nooperating data orcredentials copied. No Rootcompileractive.


## Reboot recovery and exact source restoration

A Mac reboot at 18:37UTC removed all prior /private/tmp candidates, proposals,
private fixture files and active build drivers. The previously recorded full
15-gate pass and task64/64 remain historical evidence; missing original receipt
files are not represented as newly executed verification.

The durable d013 USB delivery passed all 11 recorded file byte/SHA256 checks.
Exact later changes were recovered from owned persisted tool records plus pinned
C3 commit blobs and C9 delivery. This restored precisely tree
12d8121078becb24ecff92632f782b558e871ed6,294paths,HEAD8a0c4463. Canonical
assertCandidate passed; all541 migration checksums and539 unchanged baseline
entries match. New durable independent checkout is .codex/session-integration-
01a134ae/checkout; exact local exclusion prevents broad shared staging. Shared
source/index/operating database remained untouched by recovery.

Verified production archive SHA5819514190f60abbe1024d5ea0afb5e058c1b6cd08c0b20806999924a31d745f
was restored internally with all46355 entries and41796 file hashes checked;
compiled backend restored identical383977616 bytes/SHA1b6106b6ff43b7df55630d2e4bbae5a100c3e38457ededaede1a0b2bbd8dec02.
These are restored historical compiled artifacts, not new builds. Scoped
pre-fix refusal and human decision regressions are serialized on generated private
PostgreSQL using the canonical fixture; new fixes remain unapplied until RED joins.
Original reviewed protected-human SQL/caller and refusal patches/test helpers were
recovered durably and statically checked. Native owner owns cache recovery and a
15-minute compiler lease measured from actual launch. Competing verified Nix
Cargo check16703/PGID16699 was sent SIGTERM under integration-priority approval,
with source/cache preserved. Compression heavy jobs remain held by coordination.

## Current verification after recovery

The pre-fix public probes reproduced seven missing bound-refusal receipts and
the genuine owner approval HTTP 500 (`permission denied for table
company_principal_tokens`). Both probes joined their services and removed their
generated PostgreSQL clusters. The candidate now includes the narrow protected
authority function, its caller, refusal attribution, and public regression
checks; no service role gained direct authority-table access.

The final frozen canonical tree is
`f85e704b2f95165bf747b39d954ee58efb8185b5`: 300 changed paths, 542 migrations,
and all 539 baseline migrations unchanged. All 11 candidate hooks passed;
four package type checks passed; the drift check passed; 25 protected inventory
cases passed. The final verifier passed fresh database replay and is compiling
the full default-feature backend. Runtime and upgrade results remain pending.
Receipts are stored durably in `.codex/session-integration-01a134ae/`.

The desktop owner completed both the native build and matching compatible API
build, including its cached build gate. Paired private runtime verification is
queued behind the canonical compiler. Neither that build result nor canonical
schema replay establishes an installed, working application yet.

A separate private legacy493 candidate prepares checksum-safe reconciliation
and data-bearing upgrade tests. Its Rust and database tests have not run. Root
has not migrated, copied, restored, or cut over the operating database.

## Canonical integration verified and committed

The first final build passed in 10m34s. Seven bound public HTTP refusals all
produced matching receipts, and genuine one-shot approval completed. A later
test probe incorrectly committed a terminal token revocation and attempted to
restore it; the database correctly refused that reversal. Its failed receipt
and logs remain preserved. The verifier now uses a guarded generated-cluster
transaction to observe authority as the runtime role, then rolls back all
effects and proves the original five-table projection is unchanged.

The corrected tree `8176b131ef4c52ed5d58b4250c758bb091fa02d2` passed all 15
gates on fresh 542 and baseline 539 plus three-forward upgrade databases.
Both flows passed operator login, signed device/worker exchange and renewal,
seven matching refusal receipts, genuine human one-shot approval, five actual
capability-role checks, nine liveness probes, Papercut, OpenUI, rendered
workspace, restart persistence, and owned cleanup.

Normal hooks created isolated commit
`87fe357078e4dde637c627cb5c3c8f1c936a1227`, whose tree equals the verified
tree exactly. All 11 staged-file hooks and pre-push checks passed. The commit
hook additionally reported 15 informational complexity warnings, zero errors.
The pre-push committed secrets scan found no leaks; Console, MCP and Executor
type checks passed. The incremental bundle is verified and explicitly requires
baseline `8a0c4463f848b58e1d0f121b44aff34c54bdf73c`.

The preserved full backend is 383991184 bytes, SHA256
`19a0bc152875373d4b07dac0b7b848a073afd34b7b650f6b2c82fe6dfd9824f2`.
The verified candidate, bundle and receipts are in
`.codex/session-integration-01a134ae/`; nothing was pushed or promoted.
Legacy493 data-bearing reconciliation and the desktop owner's paired runtime
verification remain separate pending gates before any operating rollout.
