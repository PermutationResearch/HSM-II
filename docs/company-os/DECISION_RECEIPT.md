# One decision receipt

Status: draft for approval. Spec only — this slice changes no code or schema.

## Why one record

Five append-only journals already answer the same question with different
columns: what was proposed, who approved it, what ran, and what proved it.
Each is trustworthy inside its product and opaque outside it. The eval-case
work needs the same record seen from a second angle — a reusable decision
becoming a test — and that is a projection, not a second format.

The rule this spec follows: a receipt is the only place a decision becomes
verifiable, and an exception is a receipt, never an omission.

## The record

One JSON object, canonicalised (sorted keys, no insignificant whitespace),
addressed by `sha256` of everything below except `hash`.

| Field            | Content                                                                                                             |
| ---------------- | ------------------------------------------------------------------------------------------------------------------- |
| `schema_version` | `1`                                                                                                                 |
| `receipt_id`     | UUIDv7                                                                                                              |
| `scope`          | `{company_id, repo, tenant}` — whichever the product owns                                                           |
| `subject`        | `{kind, id, version}` — the aggregate or artifact decided about                                                     |
| `proposal`       | `{artifact_kind, artifact_sha256, summary}`                                                                         |
| `approval`       | `{decision, principal, principal_kind, at, policy_ref, evidence_sha256}`                                            |
| `execution`      | `{started_at, finished_at, command, exit, result_sha256, evidence_refs[]}`                                          |
| `verdict`        | `{outcome, graded_by, rubric_ref, score}` — `outcome ∈ passed, failed, exception`; `graded_by ∈ human, test, judge` |
| `exception`      | `{reason_code, note}` — present when `outcome = exception`                                                          |
| `links`          | `{causation_id, correlation_id, prev_hash, journal_seq}`                                                            |
| `hash`           | `sha256` of the canonical form above                                                                                |

Invariants, enforced where the record is written:

1. Append-only; one hash chain per `scope`.
2. `approval` precedes `execution`; `verdict` may arrive in a later, linked
   receipt, so a slow verifier never rewrites history.
3. No receipt without at least one `evidence_refs` entry.
4. `graded_by: judge` never promotes a system change on its own — it needs a
   human co-signature receipt (`approval.principal_kind = human_membership`).

5. When two sources disagree and both are right in their own context (an OLAP
   rollup against an OLTP row, a finance figure against a sales figure), the
   receipt keeps **both** as `evidence_refs`, names the owning source of each,
   and records `exception.reason_code: conflicting_sources`. It never silently
   picks one.

## Eval-case projection

A receipt becomes an eval case when the outcome is `passed` or `failed` and
the artifact is reusable text (prompt, harness, policy, query):

```json
{
  "question": "<proposal.summary>",
  "expected": { "outcome": "<verdict.outcome>", "rubric_ref": "<verdict.rubric_ref>" },
  "context": ["<exception.note>", "<execution.evidence_refs>"],
  "provenance": { "receipt_id": "…", "hash": "…" }
}
```

`outcome = exception` projects as a **negative** case whose `context` keeps
the reason: that is how "keep exceptions as context" is stored rather than
explained. Nothing here needs a rubric DSL — `rubric_ref` points at the test,
the human checklist, or the judge prompt already in use.

## Harness and policy move together

`proposal.artifact_kind` covers both halves of an agent: `policy` (prompt,
skill text) and `harness` (tool set, memory manager, context budget). The rule
MemRSI states is the one this record can enforce: a harness edit is retained
only when a receipt shows it improved results on **held-out** examples, so a
harness change cannot ride on a policy win, or the reverse.

Because our data is small and heterogeneous, the search keeps any candidate
that wins on even one example (GEPA's Pareto pool) instead of averaging the
wins away. The receipt is what makes that safe to review: each candidate
arrives with its own held-out verdict and evidence, and judge-graded verdicts
still need a human co-signature (invariant 4).

## Mapping the five journals

| Journal                                                           | Columns today                                                                                                                                       | Becomes                                                                                                    |
| ----------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------- |
| Company OS `company_journal_entries` + `company_authority_events` | `seq, source_table, source_id, entry_digest, prev_hash, entry_hash`; `aggregate_kind/id/version, event_type, actor, reason, causation_id, snapshot` | `hash`, `links.{prev_hash, journal_seq, causation_id}`; authority event → `approval` and `subject.version` |
| Hearth `task_evidence_receipts`                                   | `claim_sha256, verified_by, evidence_sha256, evidence_thread, evidence_seq`                                                                         | `verdict` with `graded_by: human`; `execution.evidence_refs` keep `(thread, seq)`                          |
| agent-me `SearchAudit` rows                                       | `iteration, artifact_sha256, distinct_from_seed, decision, reason, scores`                                                                          | `proposal` + `verdict` with `graded_by: judge`; `reason` → `exception.note`                                |
| Sentinel `sentinel_policy_audit`                                  | `changed_by, policy_before/after, diff, rationale, pattern_ids, outcome`                                                                            | `approval.policy_ref` (before/after digest) + `verdict` from `outcome`                                     |
| MailOps release proposal + deploy receipt                         | `version, digest_sha256, files, scope, excludes, approval`                                                                                          | `proposal` (files digest) + `approval` with `principal_kind: human_membership`                             |

## Order of migration

1. **Hearth** — emit a receipt beside `task_evidence_receipts`. Smallest
   surface, execution-only, and its append-only triggers already exist.
2. **Company OS** — project journal entries into receipts with a view first;
   add a table only when a second writer needs it.
3. **agent-me** — turn each audit row into a `verdict` receipt; judge-graded
   ones carry no promotion right (invariant 4).
4. **Sentinel**, then **MailOps** — wrap their audit rows; no new writers.

Each step must be reversible by dropping the projection, and none may change
how the existing journal behaves.

## Non-goals

No new service, database or queue. No rubric DSL, no RL loop, no rollout
infrastructure — GEPA reflects over traces we already keep. No change to what
any product considers approved.

## Decisions this spec needs

1. Where the canonical receipts live: the Company OS journal, or a receipts
   table of its own. Decide before step 2.
2. Whether a judge-graded verdict needs two human co-signatures or one.
