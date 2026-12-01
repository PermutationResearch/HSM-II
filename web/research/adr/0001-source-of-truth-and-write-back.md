# ADR 0001: Research Chat sources of truth and session write-back

- Status: proposed for owner adoption; implementation authorized by the owner's request to draft and implement.
- Date: 2026-11-16.
- Intended repository path: `web/research/adr/0001-source-of-truth-and-write-back.md`.
- Scope: Research Chat and its interfaces with the host workspace. This does not adopt eval cases or change the critic.

## Context

Research Chat already retains evidence, snapshots, chat history and controller checkpoints in SQLite. Architectural
reviews are also scattered through session transcripts and temporary review folders. The earlier
`process-reliability/research-engineering-decisions.md` is a review artifact, not an adopted repository decision.
A completed answer or agent summary must not silently become an architectural decision, a validated fact or an eval.

## Decision

| Information | Authoritative location | Adoption or verification |
|---|---|---|
| Research package decisions | `web/research/adr/` in the repo | Proposed ADRs remain proposals until the owner adopts them in a reviewed commit. |
| Agent operating rules | Applicable repository `AGENTS.md` files | Existing scope and precedence apply. |
| Evidence and answer contracts | Versioned JSON schemas under `web/research/schemas/` and their runtime validators | Code checks the envelope and resolves its receipts. Schemas describe observations, not guaranteed truth about markets. |
| Product eval cases and critic | Existing owner-controlled `web/research/eval/` files and critic acknowledgment | Agents may prepare drafts; they do not adopt cases, write golden labels or acknowledge the critic. |
| Evidence, snapshots, outcomes and scores | The named SQLite stores under the configured research home | Stable ids, content hashes, point-in-time cutoffs and immutable history establish provenance. A session transcript is not a replacement. |
| Cross-system architecture | Workspace TADs under `docs/workspace/tads/` in the host workspace repository | One convention; link to each participating repo and its pinned contracts. Owner review precedes adoption. |
| Session transcripts, canvases, review folders and agent memory | Navigation, drafts and derived views | They can point to authoritative records; they are not adopted decisions or independent financial evidence. |

The host repository is the versioned workspace documentation home. This establishes a location and review rule;
it does not import unreviewed historical architecture claims from other projects.

## Typed write-back

Every terminal research session records one immutable, versioned write-back receipt in SQLite. It identifies:

1. The session, canonical final status, runtime/policy identity and stop reason.
2. Each retained output: evidence id and content hash, or a proposed repo/review artifact with path and hash.
3. The authority and review state of each output. A proposal cannot claim owner adoption.
4. An explicit reason when no verified output was produced. A saved chat row alone does not satisfy this requirement.
5. Any unresolved reference as a failure to validate, rather than a fabricated receipt.

Write-back is generated and validated by the controller, not certified by the model. Session final status and inbox
consumption commit with the receipt. The final answer envelope names that receipt. Recovery reuses it; it does not
invent a replacement after showing a completed result. Evidence commits before references to it.

Engineering sessions use the same typed artifact convention for their proposed ADRs, case drafts and code commits.
Their review copies are labeled as copies; the receipt names the repo commit or SQLite record that establishes authority.

## Review and derived indexes

Agent-authored ADRs, case drafts and TADs are proposals. Owner adoption is a separate act, preserved in the repo.
The runtime exposes no operation that promotes a proposal into the critic or marks it owner-approved.
A future graph, search index or workspace page must retain the originating repo commit or SQLite receipt and its
review state. Rebuilding or deleting such an index must not remove research history or alter source records.

## Acceptance checks

- A terminal session without a valid typed receipt cannot be reported as successfully written back.
- A retained evidence reference resolves to the exact content address; a missing or changed reference is visible.
- A no-output session contains a reason, including cancellation, interruption, blocked work or conversation-only replies.
- Draft artifacts cannot be labeled adopted through the agent write-back interface.
- Parent/child and restarted sessions retain their original receipts and final statuses without repeating calls.
- Backups carry the receipt store and verify its references after restoration.
- The owner-only eval files and critic acknowledgment remain unchanged.

## Consequences

This adds a small finalization contract to the current Node/SQLite implementation. It does not require a graph database,
a wiki migration, a special execution runtime or a new model tool. The existing evidence and history remain in place.
