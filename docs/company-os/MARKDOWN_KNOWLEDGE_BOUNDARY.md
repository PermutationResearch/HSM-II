# Markdown knowledge, thin coordination

Status: source now implements offline board-minutes preparation, authenticated
proposal and human-decision records, immutable approved revisions, workflow
steps that require the current approved revision, admission-time freshness,
emergency revision revocation, and a derived pgvector index. Rollback-only
PostgreSQL authority and publication/admission race tests, isolated Rust
knowledge and delivery contracts, and the reduced-debug root library check pass.
The migrations are not deployed. The root database worker tests remain
unexecuted because the monolithic test link exceeds the available disk. No live
embedding provider, worker, customer case, backup restoration, or production
cutover has been verified.
Preparation commands have no approval authority. Automatic Console attachment
and a demonstrably thinner runtime are not established by this work. This is a
Company OS direction, not a verified claim about OMP²'s current upstream
implementation.

## Ownership

| Layer | Owns | Must not become |
| --- | --- | --- |
| Reviewed Markdown and source documents | Procedures, definitions, rationale, approved lessons | Task state, an approval, a credential, or an execution grant |
| Existing Rust coordination | Admitted context assembly, dispatch, cancellation and recovery | A competing knowledge editor or mandatory agent hierarchy |
| Existing PostgreSQL authority | Tenant permissions, claims, budgets, action identities, approvals and outcomes | An independently editable copy of the same handbook |
| Derived indexes and projections | Search, embeddings and useful extracted links | A second source of operational truth |

Markdown is the authoring surface for narrative knowledge. The existing JSON
workflow/policy declarations remain runtime inputs until a separately verified
migration exists. A handbook that describes a permission does not grant it;
discrepancies must be resolved through review, never model interpretation.
Private records and secrets stay in the appropriate protected stores.

## First slice: one portable, revision-bound context

`scripts/gestion-velora-knowledge.mjs` prepares the existing board-minutes
handbook and its four explicit workflow/policy references. It reads no meeting
records, profile records, environment files, directory inventory, or links
found inside document prose. There is no network, model call, database write,
task mutation, skill promotion, or new runtime dependency.

The file records reuse the pack export convention: `path`, `bytes`, `digest`,
and `text`. A separate versioned workflow snapshot identifies this deliberately
narrow document population; it is not a replacement pack manifest or registry.
Exact UTF-8 bytes, including BOM and line endings, determine identity. There is
no timestamp or absolute source path in the snapshot identity, so the same
documents produce the same digest in either harness's workspace.

### Prepare

Use an existing private artifact directory. Both commands refuse to overwrite
an existing output. The paths below are examples; select new filenames.

```sh
node scripts/gestion-velora-knowledge.mjs freeze \
  --out /path/to/private/experiment/knowledge.json
```

The JSON output reports `snapshot_digest` and `captured_not_approved`. Retain
that digest independently with the experiment record. Review the captured
handbook and JSON references together; a successful capture is not a reviewer
signature. `--pack DIR` selects another controlled copy of this same workflow
pack, not an arbitrary knowledge directory.

```sh
node scripts/gestion-velora-knowledge.mjs render \
  --snapshot /path/to/private/experiment/knowledge.json \
  --digest sha256:REPLACE_WITH_RETAINED_SNAPSHOT_DIGEST \
  --out /path/to/private/experiment/context.md
```

Render verifies the supplied snapshot against the retained digest, verifies
each document record, and emits Markdown from those captured bytes. It does
not reread today's live handbook. Its JSON output contains `context_digest`,
the source document digests and `prepared_not_dispatched`.

Supply the same prepared context to both agent arms through their existing
permitted attachment/context mechanism. Retain the snapshot, rendered context
and preparation metadata with the private experiment record. Record the actual
run's supplied-context evidence and any omissions/truncation separately. Do
not assume the model read a file merely because this command created it.

The task brief, active profile and private source bundle still need their own
digests and access controls. This helper does not capture those inputs or prove
that the two experimental arms had identical permissions, models or budgets.

### Guarantees and limits

- Each document is bounded to 128 KiB; a snapshot read is bounded to 4 MiB.
  Oversized, invalid UTF-8, missing or inconsistent documents fail; no silent
  truncation. Per-file metadata is checked around the read for observed changes.
- Document symlinks are rejected. Run from a stable, operator-controlled pack
  directory. This is not a filesystem sandbox against hostile concurrent path
  swaps, nor an atomic multi-document snapshot or shared-edit compare-and-swap.
- Output uses a same-directory staged file and no-clobber hard-link publication
  with mode 0600. A pre-existing file is untouched. Filesystems without hard-link
  support fail rather than silently falling back to overwrite. An interrupted
  process may leave its hidden staging directory; no automatic cache cleanup is
  performed. This does not prove crash/power-loss durability or immutability.
- A digest detects change relative to a trusted retained value. It does not
  authenticate the author, approve the content, enforce tenant permissions or
  protect against an actor who can replace both the artifact and trusted digest.
- Context warnings are explanations, not prompt-injection protection. Runtime
  policy must still enforce authorization independently of all supplied prose.
- Capture is not secret detection/redaction. Review the five selected documents
  before capture and keep artifacts private when their contents require it.

## Reviewable handbook proposals (offline preparation only)

Keep a proposed handbook in a separate draft file. Prepare a supporting Markdown
note identifying the evidence, its source references, the reason for the change,
and any uncertainty. The note is captured, not fact-checked or fetched. A note
claiming approval cannot approve anything. Do not include secrets or private
case material without the required access and retention controls.

```sh
node scripts/gestion-velora-knowledge.mjs propose \
  --snapshot /path/to/private/experiment/knowledge.json \
  --digest sha256:RETAINED_SNAPSHOT_DIGEST \
  --handbook /path/to/private/drafts/handbook.md \
  --evidence /path/to/private/drafts/supporting-evidence.md \
  --out /path/to/private/drafts/proposal.json

node scripts/gestion-velora-knowledge.mjs render-proposal \
  --proposal /path/to/private/drafts/proposal.json \
  --digest sha256:RETAINED_PROPOSAL_DIGEST \
  --out /path/to/private/drafts/review.md
```

The proposal contains the exact baseline snapshot JSON and retained digest,
fixed handbook path, base/proposed document digests, proposed UTF-8 bytes, a
complete unified replacement diff, and the evidence note with its digest.
Changing the evidence changes proposal identity. The baseline remains
`reference_only`: this command does not establish that it was approved.
Only the handbook is proposed for change; the four other workflow/policy
documents remain the captured baseline context.

Both outputs are no-clobber files with `draft_not_approved` status. Preparation
does not edit the pack, approve or activate content, append a database record,
commit Git, or dispatch a worker. There is deliberately no `approve` flag.
The snapshot renderer rejects the proposal envelope as a different schema.
This does **not** prevent someone with filesystem access from changing the live
pack and capturing it again. Runtime authority comes from the retained approved
revision in PostgreSQL, not from a newly captured filesystem snapshot.

The review renderer verifies the retained proposal digest and reconstructs the
canonical proposal, including its diff, from the captured bytes. It rejects
extra approval claims, misleading/rehashed diff text, inconsistent inner
digests, and reformatted/noncanonical artifacts. It never rereads the live
handbook, draft, or evidence note. Content is fenced as untrusted text; the
review Markdown is a view, not the authoritative proposal or an approval.

Inputs remain bounded: 128 KiB handbook, 64 KiB evidence note, 4 MiB snapshot,
8 MiB proposal envelope. Empty evidence, unchanged content, invalid UTF-8,
NUL-bearing proposal documents, and oversized inputs fail without publishing
a proposal. The diff preserves BOM, CRLF, and final-newline distinctions.

### Server-side review records — database contract, not a live product path

`migrations/20260909010000__handbook_proposal_drafts.sql` adds two narrow write
interfaces in the existing PostgreSQL authority:

- `company_handbook_submit_proposal` verifies a signed tenant context, actual
  principal bearer, matching actor, and exact company/task/run lineage. It
  retains the original proposal JSON bytes and digest, base snapshot and
  handbook revisions, proposed revision, and authenticated proposer. It
  reconstructs the complete diff and nested content digests, rejects duplicate
  JSON keys and extra approval claims, and makes submission-key replay exact.
- `company_handbook_decide_proposal` records a human's `approved` or `rejected`
  decision for one exact proposal digest, base snapshot, and base handbook
  revision. It reuses `company_review_assert_human_bearer`; an owner-role agent
  without user attestation is refused. The decision retains the human token
  identity, reviewer, bounded reason, proposed revision, and replay key.
  A new reason, outcome, or reviewer cannot overwrite an existing decision.

Runtime direct inserts, updates, and deletes are denied for both tables, and
reads require the matching signed tenant context. The original draft remains
unchanged after review; historical decisions remain after reviewer revocation.
The database accepts unambiguous, semantically exact JSON and retains its raw
bytes; the offline renderer additionally requires its canonical formatting.
The stored evidence note remains unverified supporting material, not proof of
its claims. These routines require PostgreSQL 16 or later; they do not qualify
pgrust or migrate production storage.

The rollback-only test uses the actual Node proposal CLI, actual database
identity helpers, and actual restricted runtime role. It requires a local
`*_test` database with the existing review schema **before this migration**;
it applies the migration inside its transaction and rolls back schema, grants,
and synthetic fixtures. It refuses an already-installed handbook schema rather
than silently testing a different function version:

```sh
HSM_HANDBOOK_TEST_DATABASE_URL=postgresql://127.0.0.1:5432/hsm_company_os_test \
HSM_PSQL_BIN=/path/to/psql \
node --test scripts/handbook-proposals-postgres.test.mjs
```

### Approved revision authority and HTTP paths

The authenticated routes are:

- `POST /api/company/companies/:company_id/tasks/:task_id/runs/:run_id/handbook-proposals`
  with `{submission_key, proposal_json, proposal_digest}`. It stores a draft
  and returns `draft_not_approved`.
- `POST /api/company/companies/:company_id/tasks/:task_id/runs/:run_id/handbook-proposals/:proposal_id/decision`
  with `{decision_key, proposal_digest, base_snapshot_digest,
  base_document_digest, decision, reason}`. It requires the existing verified
  human owner/admin bearer and commits an idempotent governance receipt with
  the decision.
- `POST /api/company/companies/:company_id/tasks/:task_id/runs/:run_id/handbook-proposals/:proposal_id/revisions`
  explicitly adopts the first reviewed baseline or publishes an approved
  successor. A successor must identify the expected current revision and exact
  approval record; a stale base is refused.
- `POST /api/company/companies/:company_id/tasks/:task_id/runs/:run_id/handbook-proposals/:proposal_id/revisions/:revision_id/index`
  embeds chunks outside the authority transaction, then reacquires the task
  authority lock, revalidates the principal, and writes only if the revision is
  still current.
- `POST /api/company/companies/:company_id/tasks/:task_id/runs/:run_id/handbook-proposals/:proposal_id/revisions/:revision_id/revoke`
  with `{revocation_key, reason}` records an append-only emergency revocation.
  It requires a live human owner/admin bearer and exact proposal/task/run
  lineage. Retained bytes and historical run evidence are not erased.
- `GET /api/company/companies/:company_id/tasks/:task_id/runs/:run_id/handbook-proposals/:proposal_id/revisions/:revision_id/search?q=...&semantic=true`
  returns current-revision provenance and retained chunk bytes. If the embedding
  provider is unavailable it returns lexical results with
  `semantic_status: unavailable`; it does not treat retrieval failure as
  permission or approval.

Mutation routes use the existing HTTP mutation-admission, task-scope lock, and
in-transaction governance revalidation. Search uses the read-only governed
principal path before and after any external embedding call. Refusals use the
existing API error surface; raw SQL is not an alternate caller interface.

Approval is not activation. The first baseline requires an explicit human
publication action; each successor consumes the exact approved decision and
compares the then-current authoritative base. Historical snapshots remain
immutable. An explicitly revoked revision is refused by search, fresh admission,
and recovery. File publication, if later added, must account for file/database
crash uncertainty. Revision publication changes PostgreSQL authority only; it
does not rewrite the source pack on disk.

`company_handbook_embeddings` is a derived, rebuildable index. Every vector is
bound to tenant, exact revision, deterministic chunk digest, chunk position, and
embedding space. The in-process embedding cache uses that same space in its key,
so vectors from a different backend/model/dimension are not relabeled after a
configuration change. A vector match cannot grant access, approve content, move
the current revision, or replace the retained Markdown bytes.

The PostgreSQL regression uses synthetic 768-dimensional vectors. It proves
schema compatibility, exact-chunk binding, tenant isolation, stale-revision
refusal, embedding-space separation, hybrid-result provenance, and lexical
fallback. It does **not** prove semantic relevance or live model quality. A live
Ollama/OpenAI-compatible indexing and search smoke remains required.

Delivery approval authorizes sending findings only. Trace-to-skill verification
activates `company_skills`, and canonical memory promotion writes separate Git
documents; neither is an existing handbook-approval contract. One successful
run or its evidence note must not automatically promote knowledge.

Verification: CLI regressions apply the generated patch using `git apply` in
isolated temporary directories and compare exact resulting bytes. They cover
draft separation, pinned baseline/evidence, tampering, misleading diffs, forged
approval fields, output no-clobber, and Markdown fences. This is local artifact
evidence, **not human-approval, database, or customer-workflow proof**.

## Shared document publication (source wired; full integration unverified)

Native `read`/`write`/`edit` and the governed coding-worker hashline path now
share a Unix parent-directory publication lock. The directory inode survives
atomic file replacement; the nonblocking lock covers reading the current bytes,
checking the expected digest, constructing the edit, and publishing it. A busy
directory returns `file_revision_busy`; do not blindly retry an edit with a
newly substituted digest. Reread and resolve conflicting content first.

Existing-file edits and overwrites require `expected_file_digest`, including
governed calls without a run-specific sealed contract. Missing revisions return
`file_revision_required`; stale/deleted revisions return
`file_revision_conflict`. New-file writes need no prior digest and use
no-clobber publication. Read text and its whole-file digest come from one
bounded byte capture, also through SRT; line-range display is a view of that
capture, not another read. SRT child arguments are separated from SRT's own
options and quoted as literal shell arguments.

The lock is coordination, **not authorization**. Existing ToolRegistry,
workspace containment, SRT allowlists/publication, database file leases, and
sealed pre-write checks remain in place. Native Company OS revision refusals
attempt a bounded task `dispatch_refused` or taskless governance receipt;
governed revision refusals retain lease/governance receipts and task-anchored
refusals. Receipt persistence failure does not grant permission. Standalone
tools without an active Company OS scope do not invent a ledger identity.

Pre-publication conflicts leave file contents unchanged. New-path writes may
create parent directories before a later refusal; `file_publication_started`
describes file publication, not rollback of all preparatory filesystem work.
A governed write that publishes content but then loses its database receipt
reports `file_publication_completed_receipt_failed`; reconcile the file and
evidence before retrying. Filesystem publication and PostgreSQL receipt commit
are not one atomic transaction, and a crash between them is still uncertain.

Scope: cooperating local writers on filesystems with reliable Unix `flock`,
with stable trusted ancestors. The coarse lock also serializes sibling files.
Shell writes, third-party editors, alternate hard-link paths, hostile ancestor
swaps, and unsupported/network filesystems are not certified by this change.
This is not a cross-host document authority, an approval/promotion mechanism,
or proof of power-loss durability.

Verification on September 9, 2026: a bounded harness compiling the actual
file-tool/guard sources with cached Rust 1.97 artifacts passed **13 native
tests**. The variant using the actual SRT helper, subprocess-environment code,
and installed SRT passed **14 tests** with the required localhost-listener
permission. Stale and missing revisions, overlapping publication, no-clobber
creation, SRT option handling, and literal filenames were observed failing
before their fixes or with the relevant protection temporarily removed.
Read-range identity includes BOM, UTF-8 and CRLF coverage. The harness retains
inert outer workspace/ToolRegistry and Company OS receipt seams: these results
are **not** full live application, tenant, or database verification. Root
compilation, added governed DB conflict/receipt tests, Linux execution, and
end-to-end workflow tests remain unrun. No MSRV change was made.

The local bounded harness is `/private/tmp/hsm-file-revision.tBHOzj/test.sh`;
its cached-artifact paths are machine-specific. Durable tests live in
`src/tools/file_tools.rs`, `src/tools/file_revision.rs`, and
`src/company_os/workspace_hashline.rs` for the normal root test runner.

## Canonical worker integration (source wired; root/DB runtime tests pending)

`POST /api/company/tasks/:task_id/execute-worker` accepts an optional
`prepared_knowledge` object alongside its existing authenticated request fields:

For authoritative company knowledge, callers select the exact current retained
revision rather than resubmitting document bytes:

```json
{
  "backend": "coding_worker",
  "ralph_iterations": 0,
  "prepared_knowledge": {
    "handbook_revision_id": "UUID"
  }
}
```

The host first resolves that UUID inside the task's tenant context through
`company_handbook_current_revision` and prepares exact retained bytes. This is a
preselection step, not the freshness boundary. The run-admission transaction
then calls `company_handbook_admit_revision(..., 'fresh')`, verifies the frozen
snapshot, document, proposal, and decision lineage against PostgreSQL, inserts
the run and its start evidence, and commits while holding the same transaction
advisory lock used by publication. Thus “current” means current at atomic run
admission, then frozen for that run. A publication that wins the lock makes an
old preselection stale; an admission that wins the lock commits before that
publication can change the head.

Workflow authors opt into the guarantee on a step with
`handbookKnowledge="required_current"`. The immutable step policy reaches the
task ledger; omission of host-minted approved handbook evidence then refuses
admission before run creation. Steps without this policy retain the optional
reference-snapshot behavior for experiments and workflows that do not need the
handbook.

The resulting run evidence contains the revision UUID, source proposal, human
decision when applicable, snapshot and document digests, and exact retained
bytes. A missing, historical, revoked, or other-tenant revision is refused with
reason-coded `dispatch_refused` evidence through the worker HTTP choke point.
The root database refusal tests are present and compile-checked but remain
unexecuted on this host.

Revision lineage is a reserved host-evidence field. A fresh caller that embeds a
self-asserted `handbook_revision` object beside raw snapshot bytes is refused;
only the selector above can cause the host to mint that lineage. Canonical run
recovery uses a separate validation entry point for the already-frozen evidence.

Raw snapshot submission remains a reference-only experiment interface:

```json
{
  "backend": "coding_worker",
  "ralph_iterations": 0,
  "prompt": "Prepare the board-minutes draft using the permitted source bundle.",
  "prepared_knowledge": {
    "snapshot_json": "<exact UTF-8 text of the captured snapshot file>",
    "snapshot_digest": "sha256:<independently retained snapshot digest>",
    "context_digest": "sha256:<digest reported by render>"
  }
}
```

This example omits the normal host-model binding and authentication setup; it
does not bypass them. Preserve the snapshot file text exactly inside the JSON
string; parsing and reserializing the inner snapshot can change its digest.
There is no new dispatch command or second runner. Console attachment is not
automatically wired by this change.

The existing API contract validates the fixed five-document snapshot and
reproduces the CLI's context bytes. The rendered knowledge is bounded to 32 KiB;
the final knowledge-bearing prompt is bounded to 64 KiB. Oversize or inconsistent
input is refused, never partially accepted. Other backends, Ralph iterations,
and routing changes away from `coding_worker` are refused for this input.
Credential-boundary deployments that forbid `coding_worker` still forbid it.

Knowledge is appended **after** the generic prompt controller, then goes through
the existing RuntimePolicy compiler. The final prompt must still contain every
context byte. The canonical run's existing execution envelope retains the exact
snapshot text, document revisions, context digest, byte interval in `prompt_raw`,
`truncated: false`, and an empty omissions list. Its stage is `admitted_prompt`:
**this is not a delivery receipt**. A later process spawn or manifest write can
fail. Neither an admitted prompt nor successful transport proves model attention.

The existing run-envelope digest covers this evidence. Reconnect and expired-
lease recovery validate and reuse the persisted envelope and its pinned revision.
A superseded revision remains valid for recovery, so publication cannot silently
change an existing run's knowledge. An explicit emergency revocation refuses
recovery before lease reclaim. Recovery also refuses caller attempts to replace
the frozen snapshot or revision. Knowledge participates in keyed retry identity;
requests without it retain the historical identity shape. The knowledge bytes
confer no tenant access, capability, or promotion authority. Store only reviewed,
appropriately scoped reference material: this field retains content in the run's
existing evidence storage and is not a secret-redaction service.

Verification through September 10, 2026: the focused Rust knowledge contract
suite passed 10/10,
including exact Node/Rust renderer parity, byte identity, retained revision
lineage, missing/partial context, and size limits. The focused delivery contract
suite passed 4/4, including the link from host-selected revision lineage and its
admitted prompt interval to the exact digest observed at the subprocess boundary.
The rollback-only PostgreSQL suite passed 1/1 and covers approval, publication,
idempotent rebuilding, pinned superseded recovery, emergency revocation, stale
and cross-tenant refusal, exact historical bytes, and vector isolation. A
disposable-clone concurrency test passed 1/1 after observing both lock orders:
publication waited for an admitted transaction, and old-revision admission
waited for publication then refused stale. A reduced-debug
`bash scripts/cargo-reliable.sh check --lib` completed successfully with one
unrelated dead-code warning. The focused root/DB test compiled its dependencies,
but the monolithic root-test link drove free disk to about 694 MiB and was
stopped with SIGINT before the test executable existed; this is **not a test
failure**, and tests in `src/company_os/http_worker/tests/prepared_knowledge_tests.rs`
remain unexecuted. Rebuildable Cargo artifacts were cleaned afterward. No live
worker, embedding provider, customer case, or external action was executed.

### Separate transport-delivery observation (source wired; live runtime unverified)

The hardened coding-worker runtime now records a
`task_events.coding_worker_prompt_supplied` event after the complete manifest
write succeeds and the one-time-token handshake is verified. This is separate
from `execution_envelope.prepared_knowledge.stage = admitted_prompt`.
The receipt carries the exact prompt digest and UTF-8 byte count, plus company,
task, canonical run, and dispatch-generation identity. It does not retain raw
prompt text or the run token. Compare its digest with the canonical envelope's
`prompt_digest` before associating the document revisions with that delivery.

The observation is deliberately narrow: `boundary = subprocess_stdin`,
`acknowledgement = run_token_only`, and `model_consumption = not_attested`.
The worker has not echoed a content digest, and this does not prove that a model
read or understood the prompt. A missing receipt means **delivery unproven**,
not necessarily “nothing was sent”: a crash or persistence failure can happen
after the manifest write.

Receipt persistence uses the existing company/task/run/generation lease fence.
Failure, deadline expiry, or cancellation before that checkpoint prevents
processing queued tool requests and reaches the shared process-group cleanup
path. Production entry points enable persistence; transport-only unit fixtures
explicitly omit database I/O. This does not extend coverage to the vendor-CLI,
RLM, or native model paths. The hardened adapter itself currently requires its
existing macOS containment; this work does not add Linux containment.

Caller-controlled task-event appends and harness frames may not use the reserved
delivery event name. Generic and runtime-v2 run-event ingress, plus the run-event
storage choke point, reject it as well: the legitimate observation belongs only
to the host transport's task-event path. Task forks retain these records under
`inherited_execution_event`, with original task/event/sequence provenance, rather
than claiming that the fork received the source task's prompt. This is a scoped
reservation of the new name, not certification of every historical event name.

The small Rust delivery-contract tests cover byte identity, line-ending changes,
the host-selected handbook lineage-to-prompt-digest link, the limited
acknowledgement wording, and reserved-name classification. Added
root/DB tests cover successful process delivery before tool re-entry, invalid
handshakes, stale-lease receipt failure, forged event ingress, and fork provenance.
Those root/DB tests remain **unrun** because the root test binary cannot be linked
within the shared host's current disk budget; source review and contract tests
are not replacements for executing them.

## Remaining runtime work, without a rewrite

1. Split the prepared-knowledge database integration tests into a smaller test
   target, or run the monolithic root test on a host with sufficient link space;
   then execute required-current admission, unavailable/stale refusal receipts,
   pinned recovery, and revoked-recovery refusal through the Rust worker.
2. Run a live embedding-provider smoke and measure retrieval relevance; synthetic
   pgvector fixtures only establish storage, separation, and provenance.
3. Execute the controlled-worker delivery tests and verify the new receipt in a
   real canonical run with prepared knowledge. Do not infer delivery from
   preparation or admission, or claim runtime verification from contract tests.
4. Complete the separate claim, duplicate-action, cancellation and recovery
   exercises in `WORKFLOW_VALUE_MILESTONE.md`; keep uncertainty unresolved until
   evidence permits settlement.
5. Remove or simplify one coordination mechanism only when the paired workflow
   results identify its cost and a simpler path preserves those guarantees.

Verification: `node --test scripts/gestion-velora-knowledge.test.mjs` exercises
the actual offline CLI with temporary files. It is not customer-case evidence,
live dispatch verification, or a release gate.
