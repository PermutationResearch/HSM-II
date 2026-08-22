# Review Control Tower completion audit

Audit target: `hsm-review-control-tower-my1p` and implementation Beads `.1`–`.9`.

This audit is deliberately narrower than an all-repository release claim. It records the exact Review Control Tower evidence and separately records unrelated or broader failures.

## Current verification follow-up — 2026-08-08

Fresh current-source execution now closes the PostgreSQL gap recorded below:

- the complete `company_os::review_` filter passed 65/65 against local PostgreSQL, including the
  expanded Map cases, runtime authority-forgery refusal, exact delivery scope, policy replay, and
  append-only rollback;
- the separate Reading filter passed 15/15 after a fresh five-minute Rust build;
- the pinned rollout evaluation passed 3/3 in 0.14 seconds with zero provider tokens and zero
  provider cost by contract;
- the exact PostgreSQL delivery scenario passed in 1.68 seconds, and the versioned policy
  promotion/rollback rehearsal passed in 2.23 seconds.

This is deterministic local PostgreSQL/fixture evidence. It does not claim a real external
connector acknowledgement or paid-provider invocation. The first fresh build attempt failed with
`No space left on device`; another session's already-running Cargo cleanup recovered 21 GiB, and
the corrected rerun compiled and passed. The build retained four warnings in unrelated dirty test
code.

One ledger discrepancy still blocks closure: this document records a later independent passing
verdict, but Bead `hsm-review-control-tower-my1p.9` still contains only the earlier failing
`independent_review` gate result. Until a governed replacement result with independent provenance
is recorded, `.9` remains open; this audit text is not used to overwrite the ledger gate.

## Verification matrix

| Requirement | Durable implementation | Current rollout evidence |
| --- | --- | --- |
| 1. Immutable projection binding | Broker artifact, exact repository/task/run/config digests, append-only projection ledger, stale-proof read validation | `review_intelligence` 2/2 against PostgreSQL; tenant, replay, stale, and task-non-authority assertions passed |
| 2. Deterministic manifest and Review Map | Parser-owned coordinates/IDs, model selects IDs only, risk/coverage validation, untrusted patch envelope | `review_manifest` 9/9 and `review_maps` 2/2 passed |
| 3. Console Review Map and exact focused hunks | Overview, risk order, uncovered disclosure, task-focused structural hunks, permanent Full Diff path | Console model/contract 9/9, production build/TypeScript, bundle 1/1, production browser 1/1 passed |
| 4. Typed evidence readiness | Exact scope binding and categorical failed/pending/skipped/stale/missing states; no scalar authority | `review_readiness` 4/4 and store 1/1 passed; live scenario explicitly surfaced skipped and missing evidence |
| 5. Deterministic Reading compiler | Source-coordinate remove/fold/elide, sensitive fallback, move symmetry, coordinate map, atomic failure | `reading_diff` portion of the 15/15 Reading suite passed; historical pack reported zero coordinate failures |
| 6. Canonical Reading generation/cache | Canonical model-gateway adapter, deadlines/cancellation, terminal receipts, exact cache identity, inert Console renderer | Full Reading generation/store suite included in 15/15; Console build/browser passed; Full Diff fallback remained atomic |
| 7. Finding outcomes and calibrated learning | Closed explicit taxonomy, comparable patterns, held-out gates, human-attested operator version promotion and append-only rollback | Focused promotion/rollback and ineligible-candidate paths passed. The owner routine now derives support, counterexamples, held-out eligibility, and explicit per-class bounds; exact decision keys make promotion/rollback replay-safe. The final independent verdict found no remaining security or logic error. |
| 8. Governed delivery and resolution | Exact preview/annotation correlation, protected exact-token approval, server-side connector, configuration-bound claims and receipts, per-finding sync, explicit task promotion | Focused delivery passed 1/1 after canonical token/agent/RBAC changes became append-only revocations. Broker-owned manifests and database-derived Map digests protect coordinates; SQL rejects noncanonical Map semantics and fails closed on embedded evidence until a database-owned source exists. |
| 9. Integration and rollout | Pinned eval pack, exact-artifact scenario, performance/cost bounds, docs, drift/security review | Pinned eval 3/3, affected focused SQLx paths, scoped hygiene, and rollback scenarios passed. Final source compiled with `--no-run`; the fresh independent verdict is `passed:true` with empty security and logic findings. Final PostgreSQL execution of the expanded Map variants remained unverified because approval usage was exhausted and was not bypassed. |

## Completion-definition audit

1. **Risk-ordered map and task-focused hunks:** passed by deterministic map tests, Console contracts, and browser smoke.
2. **Mechanically derived Reading with disclosure, coordinates, and fallback:** passed by Reading suite, historical eval, and browser smoke.
3. **Authoritative Full Diff and proof remain available:** passed by compiler outcomes, Console contract, browser fallback, and unchanged source-task state in the live scenario.
4. **Failed/skipped/missing proof is honest:** passed by readiness tests and the live scenario; an incorrectly `observed + missing` fixture was refused and corrected rather than normalized.
5. **Findings resolve, deliver, and promote without approval authority:** passed. Human authority is sealed and independently revocable; runtime identity rewrites cannot replace it, and Map/delivery inputs are provenance-bound.
6. **Calibration requires held-out evidence and human promotion:** passed. Candidate eligibility and class bounds are database-derived, direct candidate/event insertion is denied, and keyed promotion/rollback is exactly replayable.
7. **Approval/rejection re-enters the original exact task policy:** passed by the Console contract/browser scenario; review intelligence did not mutate source task state.
8. **No alternate authority/runtime/database/direct mutation path:** the implementation reuses PostgreSQL Company OS, broker artifacts, canonical model gateway, task admission locks, and server-side connector accounts. No Tauri, SQLite authority, Go process, browser credential, direct `gh`/`glab`, or alternate provider runtime was added.

## Performance and cost

- Before the authority/schema hardening review, the live PostgreSQL broker-to-reading-to-readiness-to-finding-to-delivery-to-promotion scenario completed its test body in approximately 1.3 seconds. Because the schema and authority path changed afterward, this is historical performance context, not final completion evidence.
- The pinned three-case deterministic historical eval completed within its enforced 2,000 ms budget and incurred zero provider tokens and zero provider cost.
- Canonical Reading generation has bounded deadlines/tokens and stores latency, output-token, cache, and gateway-ledger receipts. The focused store fixture retained a 321 ms / 87 token receipt.
- Compression ratio alone is not a promotion criterion; semantic anchors, forbidden omissions, false positives, accepted yield, and human review remain gates.

## Recovery and rollback

- Malformed/cancelled Reading generation atomically falls back to Full Diff without partial model rendering.
- Unknown connector outcomes retain the stable provider idempotency identity for safe retry, and late failures cannot overwrite a durable delivered attempt.
- Setting connector policy `review_delivery_enabled=false` prevents new configuration-bound delivery/synchronization claims. Already-committed claims must drain or be reconciled before the lane is declared quiesced; receipts remain immutable.
- Calibration rollback appends a reversal event and restores the prior active candidate; the focused live calibration test rehearses this path.
- Immutable artifacts, maps, readings, outcomes, receipts, sync events, and policy events are retained. Rollback is roll-forward control, never evidence deletion.

See [REVIEW_CONTROL_TOWER_OPERATOR_GUIDE.md](./REVIEW_CONTROL_TOWER_OPERATOR_GUIDE.md) for the operating and incident procedure.

## Honest exceptions

- The first SQLx delivery run lacked `DATABASE_URL`; it did not execute the database test. The configured rerun passed.
- The first rollout-eval compile failed on a `&String`/`&str` mismatch; the corrected rerun passed 2/2.
- The first expanded live scenario correctly refused an invalid `observed + missing` evidence fixture; the typed correction passed.
- A broad `company_os::review_` sweep passed 60 tests but hung in an older review-annotation membership test and was interrupted with exit 130. It is not a pass. Explicit Control Tower module runs subsequently passed 28/28, and the separate Reading suite passed 15/15.
- The repository-wide formatting check remains known-red from unrelated pre-existing drift. Scoped Review Control Tower formatting is checked instead.
- The broad all-library suite was not rerun for this audit. Earlier repository evidence remains known-red; no all-tests-pass claim is made.
- The first stricter delivery-unit run used an invalid adversarial assumption about old-side coordinates in a two-sided hunk; the corrected invalid-side fixture passed 1/1.
- The first pinned eval rerun passed 2 cases and failed 1 because its completeness validator used `lines()` while the compiler maps `split('\n')`, including the trailing empty physical row. The validator was aligned to the compiler domain and the rerun passed 3/3.
- The first post-hardening delivery-store build failed before tests because an `unwrap_err` assertion required `Debug` on the connector wrapper; the corrected build compiled.
- The first post-hardening PostgreSQL invocation again lacked `DATABASE_URL`. The documented-URL rerun then failed before migrations with sandbox `PermissionDenied`; the approved rerun later exposed an unnecessary `FOR SHARE` privilege requirement and then an ambiguous PL/pgSQL `start_line`. Both were corrected, and the focused fresh-schema delivery scenario passed 1/1. The combined PostgreSQL suite was subsequently denied before execution at the escalation account usage limit and is not represented as green.

## Final independent-review status

The final replacement verdict is **passed** (`passed:true`) with empty
`security_concerns` and `logic_errors`. The authority-revocation ledger,
broker-owned manifest, database-derived Map digest and semantic boundary,
database-derived candidate eligibility, and keyed policy replay/lineage checks resolved
the previous findings. Persisted Maps fail closed on embedded evidence until a
database-owned evidence source exists.

The reviewer retained one honest verification gap: after the final NULL/string/evidence
patches, approval usage exhaustion blocked PostgreSQL execution before it started. The
expanded adversarial Map cases and valid `summary="v"` case compile but were not run.
The final lib test target compiled with `--no-run`; scoped rustfmt, `git diff --check`,
and red-squigglies passed. No force, bypass, or fabricated green database result was used.
