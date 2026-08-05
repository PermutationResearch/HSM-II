# Review Control Tower operator guide

The Review Control Tower turns one immutable broker-published patch into advisory review intelligence. It helps an operator decide where to look; it never replaces the Full Diff, changes task approval state, or delivers externally without an exact-payload human approval.

## Normal review flow

1. Open Workspace Review for the task and run. Confirm the artifact, commit, workspace generation, and proof are fresh.
2. Start in **Overview**. Work risk-first through the Review Map and inspect uncovered hunks before treating the map as complete.
3. Use **Focused** for the exact hunks behind one concern. Use **Reading** only as a non-applicable reading projection; its retention ratio, sensitive-path handling, compiler refusals, and coordinate links must remain visible.
4. Use **Full** whenever the projection is stale, a coordinate does not round-trip, a sensitive change falls back, or the reviewer needs context that was compressed. Full Diff is always authoritative.
5. Read the evidence vector categorically. `failed`, `skipped`, `stale`, `pending`, and `missing` are distinct states. None is equivalent to passed.
6. Record explicit finding outcomes. Advisory focus progress—especially `ignored`—is not calibration evidence.
7. Approve or reject through the existing exact-task policy path. Review intelligence has no approval authority.

## External delivery

Delivery is a two-step external effect:

1. Preview the exact summary, finding/outcome/annotation identities, hunk/path/line coordinates, destination, and payload digest.
2. A human-attested operator principal approves that exact digest. Company OS proves the exact live principal token, active owner/admin workforce role, protected user identity, and protected user RBAC binding; it does not infer biological presence from an agent name. Human-attestation rows and user RBAC bindings are provisioned outside `hsm_company_runtime`, which has no authority to mint or alter them. Sending then uses only the connector/account/provider/configuration identity pinned into the preview and one stable provider idempotency identity. Browser requests never carry connector credentials.

Provider acknowledgement and resolution are synchronized per finding as append-only evidence. Synchronization does not create tasks. Only an `accepted` or `disputed` finding that the provider still reports unresolved can become a normal Company OS task, and only through the separate human-attested owner/admin promotion action.

## Failure and recovery

| Failure | Safe response |
| --- | --- |
| Artifact or projection is stale | Stop using the projection; reopen Full Diff and generate a new projection from a fresh broker artifact. |
| Model timeout, cancellation, malformed plan, or compiler refusal | Keep the atomic Full Diff fallback. Do not surface partial model output. |
| Connector timeout or connection loss | Treat the outcome as unknown. Retry the same delivery batch through Company OS after its delivery claim is no longer active; the stable connector idempotency key prevents a second remote comment. Never retry with direct `gh`, `glab`, browser tokens, or an ad hoc webhook. |
| Provider receipt conflicts with the durable receipt | Stop delivery and investigate. Do not overwrite either identity. |
| Resolution sync is unavailable | Leave the finding unresolved and retry sync later. Do not infer acknowledgement or resolution. |
| Eval pack misses an anchor or exceeds a gate | Refuse prompt/compiler/policy promotion and keep the current version active. |
| Evidence is failed, skipped, stale, or missing | Preserve that state in readiness. Do not convert it to passed or a scalar confidence. |

## Rollback rehearsal

Rollback is evidence-preserving and does not delete immutable review rows.

1. Stop admitting new delivery and synchronization requests, then set connector policy `review_delivery_enabled` to `false`. This prevents new configuration-bound claims; it does not cancel a claim that already committed.
2. Drain and reconcile already-claimed work. Do not declare delivery quiesced until there are no `started` delivery attempts with an unexpired lease and no synchronization claims in `claimed` state. Unknown or expired work remains evidence to investigate; never delete or overwrite it to make the count green.
3. Confirm the quiesced state with read-only queries against `company_review_delivery_attempts` and `company_review_delivery_sync_claims`, scoped to the company and connector configuration being disabled.
4. Roll back a promoted review-policy candidate through its recorded promotion event. The rollback endpoint appends a reversal event and restores the previous active candidate; it does not edit the candidate or its held-out evidence.
5. Stop requesting Reading generation if its policy/compiler is suspect. The Console continues to offer Full Diff, and existing Reading rows remain non-applicable historical evidence.
6. Regenerate stale projections from a new exact artifact/config identity. Never mutate an old projection, map, readiness snapshot, Reading outcome, finding outcome, delivery receipt, or calibration event.
7. Re-run the focused rollout gate and mutation inventory before re-enabling delivery or promoting a replacement policy.

The rehearsal is successful only when the prior policy version is active again, new delivery claims are disabled, the in-flight claim counts have drained to zero, receipts remain intact, Full Diff remains available, the source task state is unchanged, and all historical evidence remains append-only.

## Rollout gates

The executable pack is [eval-pack-v1.json](../../config/review-control-tower/eval-pack-v1.json). It requires 100% semantic-anchor recall, zero forbidden omissions, zero coordinate failures, sensitive-path fallback coverage, a bounded deterministic runtime, and zero provider tokens/cost for the compiler-only evaluation.

Before enabling the workflow broadly, require:

- the live PostgreSQL exact-artifact scenario;
- focused manifest, map, readiness, Reading, calibration, and delivery suites;
- Console contract/build/browser evidence;
- mutation inventory with zero classification, review, and scope errors;
- critical drift count of zero;
- an independent architecture/security approval;
- a recorded rollback rehearsal and this operator guide.

Known broad-suite failures or unrun checks must be reported explicitly. Focused evidence cannot be described as an all-repository pass.
