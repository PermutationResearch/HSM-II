# Governed TTSR runtime

Company OS treats Test-Time Self-Reflection as an optional production runtime,
not as an ambient model capability. No trainer is bundled or enabled by
default.

## Authority and configuration

The deployment-owned `HSM_TTSR_TRAINER_ALLOWLIST_JSON` value is a JSON array of
versioned trainer policies. Each policy pins the only executable and arguments
that may run, its SHA-256 file digest, adaptation algorithm, base-model digest,
separate Student and Teacher prompt receipt digests, timeout, round and variant
ceilings, and the minimum held-out improvement.

These prompt receipts are deployment-configuration receipts: each digest binds
the exact prompt bytes in the allowlisted policy. They are not Company OS
tenant-authored prompt-artifact receipts, and the runtime does not represent
them as such. Moving trainer prompts into tenant-governed prompt programs is a
separate promotion path, not an implicit side effect of TTSR admission.

Example shape (digests abbreviated here only; live values must be complete
lowercase `sha256:` digests):

```json
[
  {
    "key": "grpo-local",
    "revision": 1,
    "executable": "/absolute/non-symlink/path/company-ttsr-trainer",
    "executable_digest": "sha256:...",
    "arguments": ["--owned-session-protocol-v1"],
    "algorithm": "grpo_lora",
    "base_model_digest": "sha256:...",
    "student_prompt_receipt_digest": "sha256:...",
    "teacher_prompt_receipt_digest": "sha256:...",
    "student_prompt": "Solve each governed sample and expose the reasoning trajectory.",
    "teacher_prompt": "Diagnose failed trajectories and synthesize targeted variants.",
    "timeout_seconds": 900,
    "max_rounds": 4,
    "max_variants_per_round": 8,
    "min_score_improvement": 0.05
  }
]
```

Policy loading refuses relative paths, symlinks, missing files, duplicate
`key + revision` identities, malformed bounds, equal Student/Teacher prompts or
receipts, prompt/receipt hash mismatches,
and executable digest drift. Company OS binds the executable's content digest,
device, and inode after broker revalidation and the durable cleanup arm. The
adapter snapshots those verified bytes into a process-owned executable file
descriptor and invokes that descriptor for every `baseline`, `adapt`, and
`destroy` subprocess, so later pathname replacement cannot change what runs.
Arguments are persisted as recovery policy, so they must contain no credentials
or other secrets.

## Invocation contract

`POST /api/company/companies/{company_id}/ttsr/sessions` is the authenticated,
policy-scoped production caller. It accepts a company run, live broker-managed
workspace slug, exact trainer identity, exact policy-pinned prompt receipts,
sample-level dataset evidence, and an idempotency key. It returns a durable
queued session; it does not wait on training.

Dataset evidence contains stable sample IDs and bounded sample content for both
adaptation and held-out splits. Company OS derives every content SHA-256,
seals the content in the immutable tenant-scoped invocation, passes the sealed
manifests to the trainer, refuses duplicate identities, and rejects overlap by
either sample ID or derived content digest. Snapshot and split-receipt digests
are server-derived; no caller-supplied content hash is trusted.

The supervised worker:

1. atomically claims a queued session and persists `cleanup_state=pending`;
2. revalidates the allowlist, prompt pins, dataset evidence, broker clone
   ledger, isolation receipt, filesystem identity, and run binding;
3. records the exact invocation receipt before calling the trainer;
4. heartbeats while the bounded Student/Teacher adapter runs and immediately
   drops the trainer future if claim renewal fails;
5. persists the redacted outcome and validated destruction receipt through
   receipt-checking database settlement functions;
6. durably claims broker workspace release and reconciles or deprovisions the
   clone before confirming that ownership is released.

Only one session may own a `(company, workspace)` while workspace release is
pending. Every execution, cleanup, or release claim also receives a random
single-claim capability. Company OS persists only its SHA-256 digest and
requires the raw capability for arm, heartbeat, terminal, cleanup, capability
issuance, and release settlement; a visible `worker_id` is observability, not
authority.

If the process disappears, the claim becomes stale. A recovery pass records an
honest `abandoned` terminal outcome, invokes session-scoped destruction with
the immutable policy snapshot originally admitted for that session, and
changes cleanup to `confirmed` only after a valid receipt. Recovery and
workspace-release operations renew their own claims; losing the claim kills
their subprocess future. Failed cleanup or release remains visible and
retryable; neither is projected as success.

`POST /api/company/companies/{company_id}/ttsr/sessions/{session_id}/cancel`
is the governed cancellation boundary. Queued sessions become terminal without
creating trainer state. Running sessions record an immutable cancellation
request; the owning worker observes it through its next lease renewal, drops
the active trainer future, and leaves the durable session-scoped cleanup for a
single recovery claimant. Success settlement locks the session and requires no
committed cancellation request, so a committed cancellation cannot later be
projected as success.

`GET /api/company/companies/{company_id}/ttsr/sessions/{session_id}` requires an
authenticated company read principal and returns the
status, policy/prompt/dataset receipts, redacted outcome, cleanup and workspace
release states, and terminal error without exposing sample content or
adapter-owned state references.

Set `HSM_TTSR_WORKER=0` to disable the worker entirely. With no valid current
allowlist, enqueue returns service unavailable and the worker starts in
recovery-only mode: it refuses new execution claims while continuing persisted
cleanup and workspace-release obligations from their immutable policy snapshots.

## Trainer protocol

The allowlisted executable receives one final operation argument: `baseline`,
`adapt`, or `destroy`. It reads one bounded JSON request from stdin and writes
one bounded JSON response to stdout. Company OS clears its environment, fixes
its working directory to the broker-revalidated root, applies one operation
timeout, and never invokes a shell.

This path enables governed ephemeral adaptation only. Promotion of a resulting
model or RuntimePolicy remains a separate review, held-out verification,
canary, activation, and rollback workflow.
