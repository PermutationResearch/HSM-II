# Company OS AgentChat: go-to-market ship review

**Decision date:** 2026-09-16  
**Status:** Consolidated decision memo; supersedes the original review and its later addendum  
**Review mode:** Read-only review followed by editorial consolidation. The original review did not modify the repository, beads ledger, or database. This consolidation changes only this document.

## 1. Release decisions

This review covers two different products and does not assign them one blended verdict:

| Release profile | Decision | Decisive remaining conditions |
|---|---|---|
| Public consumer Beta/GA | **NO-SHIP** | Gateway enforcement, per-user identity, server-authoritative history, complete safety coverage, complete deletion, public distribution and billing, client hardening, observability, on-call ownership, consumer-quality evaluation, and committed reproducible release evidence remain incomplete. |
| Attended private Alpha under ADR 0002 | **NOT READY** | B-01 and B-13 remain open. The scoped B-02, B-04, B-06, and B-09 controls must be verified from one clean release candidate, and the phone-escalation procedure must be exercised. |
| Any paid tier | **NO-SHIP** | Independently blocked by per-user identity and revocation, billing and entitlement delivery, complete deletion, observability, support/on-call readiness, and a publicly deliverable artifact. |

The implementation reviewed is an authenticated operator Console, not an anonymous consumer chatbot. Requirements that apply only to a public or paid product are identified separately below; they are not silently imposed on the attended private Alpha.

## 2. Evidence snapshot and limitations

### Original review snapshot

- Branch: `fix/company-os-fixture-isolation`.
- Worktree: the original review did not record an absolute worktree path.
- Commit: **not captured**. This prevents exact reconstruction of the reviewed tree.
- Working tree: 582 dirty entries, reportedly 85 commits ahead of an origin last pushed 2026-08-29.
- Diff fingerprint: **not captured**.
- Evidence method: static call-path tracing and file/line inspection, four read-only role reviews, selected local checks, and reported external probes.

File/line citations in the historical appendix identify the original review location, but they are not stable identifiers in a dirty tree. A future ship review must record a commit SHA, a patch or diff digest, and immutable evidence artifacts before making a decision.

### Editorial consolidation snapshot

These values identify only the tree in which this memo was consolidated; they must not be mistaken for the original review snapshot:

- Worktree: `/Users/cno/hyper-stigmergic-morphogenesisII`
- Branch: `fix/company-os-fixture-isolation`
- HEAD: `d5ae096836e695435ac3b90228605b51bf1ac91b`
- Dirty entries: 601
- Commands run on 2026-09-16: `git rev-parse HEAD`, `git rev-parse --show-toplevel`, `git branch --show-current`, `git status --short | wc -l`, and `git worktree list --porcelain`; all exited 0.

### Recorded verification evidence

| Evidence | Result | Reproducibility qualification |
|---|---|---|
| Initial Console test chain | 439 total; 423 passed; 0 failed; 16 live OpenRouter tests skipped | Reported by the original review. Raw command transcript and immutable output artifact were not attached. |
| Later Console test chain | 470 total; 454 passed; 0 failed; 16 live OpenRouter tests skipped | Reported by the implementation session. Raw command transcript and red/green mutation transcript were not attached. |
| TypeScript check | `tsc --noEmit` reported clean | Command output artifact was not attached. |
| New-module lint | Reported clean under Console oxlint | Broader lint still had unrelated failures; raw output was not attached. |
| Supply-chain gate | Pass at `docs/company-os/evidence/supply-chain/2026-09-16T12-00-00-000Z-supply-chain-gate.json` | Immutable repository artifact exists. It records 29 excepted Cargo findings and zero npm findings. |
| Console dependency audit | `npm audit --omit=dev` reported 0 vulnerabilities | Result is also represented in the supply-chain artifact. |
| Console build | Reported passing with Next.js 16.3.5 | Raw build log was not attached. |
| Rust verification | `cargo check --lib` did not complete; Rust unit tests were not run | Build lock contention and insufficient disk for the root test link were reported. |
| Live stack and browser checks | Not run | No live HTTP, streaming, browser, or accessibility result is claimed. |

The regression tests listed in section 3 are **coverage added**, not demonstrated red/green regression proofs. No evidence bundle shows removal of each fix, an observed failure, restoration of the fix, and an observed pass.

### External probes and advisories

The original review reported an install URL returning 404, a container image returning 403, no releases, and an unresolvable repository. It did not record the exact URLs, timestamps, request commands, response headers, or output artifacts. Those observations are therefore useful leads, not reproducible release evidence.

The original npm evidence is preserved in `docs/company-os/evidence/supply-chain/2026-09-15T06-17-39-796Z-supply-chain-gate.json`. The two critical Next.js advisories were:

- `GHSA-p293-qw3h-jr36` — unauthenticated remote code execution on Windows-hosted servers.
- `GHSA-2xp9-vwfh-vxw4` — unauthenticated remote code execution in the Image Optimization API for AVIF input.

The later dependency update removed all npm exceptions. The 29 Cargo exceptions were carried forward rather than re-audited and expire on 2026-10-15.

## 3. Current blocker ledger

Lifecycle states are evidence states:

- **Open:** required implementation is absent or not available in this snapshot.
- **Implemented:** code exists, but proportionate verification is missing.
- **Verified:** the recorded scoped checks passed; this may still be only a partial solution for a broader release profile.
- **Closed:** the complete requirement for that release profile is verified in a clean, committed release candidate.
- **Partial** is a scope modifier, not a lifecycle state: for example, `Partial — Verified` means a tested slice exists while the full blocker remains open.

No blocker is marked Closed because the work is uncommitted, B-13 remains open, and no clean release-candidate gate was run.

| ID | Current evidence state | Attended private Alpha | Public consumer / paid tier | Evidence required to advance |
|---|---|---|---|---|
| B-01 — Console chat bypasses spend, token, and kill-switch gateway controls | **Open**. Separate work was started but is outside this snapshot. | Blocking | Blocking | One Console turn creates `spend_events` and `llm_gateway_events`; `llm_kill_switch=true` refuses it; run on the release candidate. |
| B-02 — Chat rate limiting | **Partial — Verified.** Both routes now limit by bound principal; local coverage was added. Upstash is used when configured, otherwise the store is process-local. | Scope acceptable only after clean-candidate verification | Blocking for multi-replica public service until a shared store is mandatory and load-tested | Default-on contract test, per-principal isolation, multi-replica shared-store test, and 429/`Retry-After` evidence. Coverage: `scripts/agent-chat-transport-hardening.test.mjs`. |
| B-03 — Shared operator secret and no public-user lifecycle | **Partial — Verified.** Unset-secret behavior now fails closed unless explicitly opened, and chat requires a company-bound principal. Per-user identity, expiry, refresh, and revocation remain absent. | Not an ADR 0002 gate if access remains attended and allowlisted | Blocking | Per-user session lifecycle and revocation tests; entitlement binding for paid users. Coverage: transport hardening and security regressions. |
| B-04 — Stored injection and cross-user disclosure through shared memory | **Partial — Verified.** Corrected mechanism: raw turns were never live writes. The live risk was model-written compaction summaries stored in shared memory plus unfenced injection of company memory into prompts. Retrieved sections are now fenced, conversation archives are excluded from automatic injection, and the dead raw-turn persistence module was removed. | Scope acceptable only after clean-candidate and multi-principal verification | Blocking until isolation and disclosure behavior are proven for the public identity model | Integration test proving user A's conversation archive is absent from user B's prompt and untrusted retrieved content cannot escape its fence. Coverage: `scripts/prompt-data-fence.test.mjs`. |
| B-05 — Client-authoritative history and replay | **Partial — Verified.** Idempotency coverage exists; explicit keys are accepted and short derived-key replay suppression covers double sends. Server-authoritative history is not implemented. | Blocking if more than one trusted operator supplies history | Blocking | Canonical server-side history, forged-assistant-turn test, explicit client idempotency keys, and shared-store failure behavior that does not silently permit duplicate billing. Coverage: `scripts/agent-chat-turn-idempotency.test.mjs`. |
| B-06 — Content safety | **Partial — Verified.** A deterministic floor and input/final-reply classifier were added. The classifier can fail open outside fail-closed/strict mode, precision is unmeasured, and worker/skill replies are not output-screened. | Blocking until the limited policy is explicitly accepted and exercised for the Alpha scope | Blocking | Canonical positive and benign-negative suite, classifier calibration, enforced unavailable-classifier policy, worker/skill output screening, multilingual and indirect-injection coverage. Coverage: `scripts/chat-safety-policy.test.mjs`. |
| B-07 — Vulnerable Console dependencies | **Partial — Verified.** Next.js 16.3.5, PostCSS 8.5.28, and `images.unoptimized` were reported built and audited; the npm gate is green. Cargo still has 29 time-limited exceptions. | Not blocking on the npm findings after clean-candidate verification | Blocking for public release until the committed gate and remaining Cargo posture are accepted or remediated | Commit the gate and lockfiles; re-run build/audit from a clean tree; re-audit or explicitly accept each Cargo exception before 2026-10-15. |
| B-08 — Conversation deletion | **Partial — Implemented.** The task conversation endpoint clears task notes and tagged chat memory and emits receipts. Rust chat-thread rows and attended-harness NDJSON are not covered; Rust tests were not run. | Required before handling real personal data | Blocking | One public deletion seam covering every store, retention proof, and integration test asserting all stores are empty. Coverage: `scripts/agent-chat-conversation-delete.test.mjs` covers only the implemented slice. |
| B-09 — No public artifact or checkout | **Partial — Verified.** The marketing site now states paid plans are unavailable and disables their calls to action. No public signed artifact or checkout exists. | Alpha pricing condition satisfied after clean-candidate verification | Blocking | For public/paid: signed downloadable artifact, resolvable distribution, checkout and entitlement path, and recorded probes with exact URLs. Coverage: marketing renderer check and `scripts/company-os-task-templates.test.mjs`. |
| B-10 — Concurrent send and no Stop control | **Open** in this snapshot; separate work was started elsewhere. | Risk acceptance required; preferably blocking | Blocking | Browser test for second send, Stop during streaming, request abort, and partial-reply handling. |
| B-11 — Remote-image exfiltration | **Open** in this snapshot; separate work was started elsewhere. | Blocking unless remote rendering is disabled | Blocking | Image proxy or allowlist, CSP `img-src`, and browser tests for remote images and unsafe links. |
| B-12 — No measured chat SLO or pager | **Open** | Requires documented phone escalation and an exercised fallback | Blocking | TTFT, error rate, tokens, tool success, safety blocks, dashboards, alerts, and one pager test. |
| B-13 — Uncommitted and non-reproducible release state | **Open** | Blocking | Blocking | Commit and push the decision/evidence artifacts and fixes; record SHA and diff digest; run the readiness gate on a clean tree; attach command transcripts and immutable results. |

## 4. Release-profile gates

### Attended private Alpha

The Alpha remains **NOT READY**. Before inviting anyone outside the founder:

- close B-01 and B-13;
- re-run the scoped B-02, B-04, B-06, B-07, and B-09 checks against the same clean candidate;
- either close B-11 or disable remote model-rendered images;
- document and exercise the phone-escalation procedure;
- name the release approver and the person covering operational escalation;
- record accepted residual risks, especially B-03, B-05, B-08, B-10, and B-12.

### Public consumer Beta/GA

The public product remains **NO-SHIP** until every B-01 through B-13 requirement applicable to that profile is Closed, consumer-quality and safety evaluation is gated in CI, a load run establishes TTFT and error targets, and privacy/legal/customer-support workstreams have their own approval evidence.

### Paid tier

Paid access remains **NO-SHIP** even if the private Alpha gate becomes green. At minimum it requires per-user identity and revocation, billing and entitlements, complete deletion, observability and support ownership, a deliverable artifact, and verified refund/incident processes.

## 5. Verification backlog

| Test | Type | What it proves |
|---|---|---|
| Console turn produces gateway and spend rows; kill switch refuses | Integration | B-01 |
| Default limiter under rapid traffic; per-principal and multi-replica isolation | Contract/load | B-02 |
| Forged assistant history and mismatched company ID | Security | B-05 and tenant refusal |
| User A archive absent from user B prompt; fence-escape corpus | Security | B-04 |
| Replay one request twice and observe one billed turn | Contract | Idempotency and billing |
| Disconnect at 40%, reconnect, and reconcile billing/persistence | Chaos | Stream recovery |
| Hung upstream dependency fails within the declared deadline | Chaos | Timeout discipline |
| Concurrent streams with TTFT p50/p95/p99 and open-descriptor counts | Load | Capacity and B-12 |
| Delete one conversation and inspect every persistence store | Integration/privacy | B-08 |
| Harmful and benign prompts on request, conversational response, worker output, and skill output | Safety | B-06 |
| Paraphrased, multilingual, and tool-mediated injection corpus | Safety | B-04/B-06 robustness |
| Grounding and citation entailment scorer | Evaluation | Consumer answer quality |
| CI evaluation with committed fixtures and captured green output | CI | Non-decorative release gate |
| Second send, Stop, refresh, unsafe link, and remote image | Browser E2E | B-10/B-11 |
| Screen reader announces streamed text | Accessibility | Public-client readiness |
| Supply-chain gate after exception expiry | CI | B-07 expiry behavior |

## 6. Evidence collection contract for the next ship review

The next decision record must include:

1. absolute worktree, branch, full commit SHA, dirty-file count, and a SHA-256 digest of the reviewed diff;
2. exact command, UTC timestamp, exit code, and immutable output path for every build, test, audit, probe, and gate;
3. advisory identifiers and affected/resolved versions rather than prose such as "two criticals";
4. exact external URLs, request method, timestamp, status, and response headers for availability probes;
5. an evidence label on every conclusion: static trace, unit test, integration test, browser reproduction, live probe, or reported-but-unreproduced observation;
6. red/green proof before describing a regression test as "goes red without the fix";
7. one clean release candidate for all sign-off checks rather than results collected across moving dirty worktrees.

## Appendix A — Superseded baseline findings

This appendix preserves the initial review history. When it conflicts with section 3, section 3 is authoritative.

- The initial review found that Console chat bypassed the model gateway, chat limiting was opt-in, authentication used one shared secret, history was client supplied, no safety classifier existed, vulnerable npm packages were excepted, deletion was absent, pricing implied unavailable paid products could be purchased, streaming lacked Stop/concurrency protection, remote images could exfiltrate data, chat observability and paging were absent, and release evidence was uncommitted.
- **Corrected B-04 baseline:** raw operator and assistant turns were not written by the live path. `persistConversationMessage` existed only in dead `agent-chat-stream-conversation.ts`. The live exposure was a model-written compaction summary stored at shared scope and later company-memory retrieval rendered into prompts without trust-boundary fencing.
- The initial role review also identified non-resumable streams, missing upstream timeouts, unchecked model-supplied citations, a production-model-default evaluation judge, absent consumer-quality evaluation, no client analytics/error reporting, and incomplete accessibility feedback.
- External availability outcomes from that review are not closure evidence because their exact targets and transcripts were not preserved.

## Appendix B — Implementation work incorporated into the current ledger

The former addendum is now represented directly in section 3. Its implementation claims were:

- default-on per-principal chat rate limiting;
- fail-closed operator authentication unless explicitly opened, plus company-bound chat principals;
- retrieved-content fences and exclusion of conversation archives from automatic memory injection;
- turn idempotency and short replay suppression;
- deterministic and classifier-based safety screening for the direct conversational path;
- Next.js/PostCSS updates, disabled image optimization, and a green npm audit;
- a task conversation-deletion endpoint covering task notes and tagged memory;
- truthful unavailable pricing and disabled paid calls to action.

Those claims remain **Implemented** or **Verified** rather than Closed for the reasons recorded in section 3.

## Appendix C — Positive engineering evidence

- `agent_chat_queue.rs` has append-only inputs, idempotency, a per-thread lock, and lease recovery; the Console simply does not use that path.
- Secret redaction is applied at server-side memory and queue ingress.
- Provider cancellation is wired to a child `AbortController`, and both routes carry `req.signal`.
- The streaming route is designed to emit exactly one terminal `done` or `error` event.
- Request limits count actual bytes rather than trusting `Content-Length`.
- Tool-loop cycle detection and context compaction are deterministic and inspected by tests.
- Dataset content hashing is used across evaluation and governance.
- Markdown does not enable raw HTML execution.
- The SLO configuration explicitly reports uninstrumented signals instead of presenting them as measured.
