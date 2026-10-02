# Release gate: P0 blockers and owner paths

**Status:** `releaseGate = blocked` until P0-1 … P0-5 are closed on `main` and the
MailOps/outbound bundle routes through the same approval core.

**Source:** `claudedocs/COMPANY_OS_SYSTEMS_REVIEW_2026-10-01.md` and
`claudedocs/REPO_STRUCTURE_REVIEW_2026-10-01.md`, both at HEAD `c8ca7073`.
File/line cites are from those reviews (each marked `[verified]` there); re-verify
against source at merge time.

**Rule.** Every P0 is an invariant implemented twice, and the second
implementation is the open one. The fix is to delete the second implementation —
not to add a third. No capability flips to `release-supported` while any row
below is open.

## The five blockers

| ID | Invariant | Open second implementation | Single owner path |
| --- | --- | --- | --- |
| **P0-1** | A human decides external effects | Any `company_os:tools` principal can decide an approval; separation is "not literally the run string" | `tool_call_approvals.rs` + effect-class through the catalog + MailOps/outbound on the same gate |
| **P0-2** | External sends need approval | Catalog wrapper classed `database_mutation` loses the `ExternalMutation` effect class | effect-class taxonomy survives wrapping; the gate sees external-send |
| **P0-3** | Autonomy is granted by humans | HITL learning flips ask→auto after 3 self-recorded overrides | autonomy transitions require a human principal + receipt; no agent-written ask→auto |
| **P0-4** | Prompt changes are reviewed | Any note with `meta.kind=="harness_overlay"` renders as an unfenced overlay | instruction-plane writes gated/reviewed like policy |
| **P0-5** | Stop means stop | AgentChat reads neither the kill switch nor `cancel_requested_at` | kill switch cuts AgentChat and every vendor child path |

## Founder reads (binding)

- **P0-1** Separation of duties is broken. "Not the same run string" is not SoD.
  Decider must be a different human principal (or explicit role), enforced in the
  approval core — not convention.
- **P0-2** Side-effect taxonomy must survive wrapping. If the gate can't see
  external-send, the moat is cosmetic.
- **P0-3** Agents must not widen their own autonomy. Overrides need a human
  receipt or they're theater.
- **P0-4** The instruction plane is the control plane. Unreviewed writes = silent
  policy change.
- **P0-5** A kill switch that doesn't kill is a lie. One switch, all drivers.

## Owner paths in code

### P0-1 — human-only deciders, derived authority
- Open path: `tool_call_approvals.rs:420-480` (route), `:346-353` (separation
  check), `run_requester` at `:57`; `REQUIRED_AUTHORITY_KEY` has no production
  writer.
- Fix: decide path requires `decider_principal_kind='human_membership'` + active
  membership; `required_authority` derived server-side from the effect class at
  request time (never optional, never caller-supplied).

### P0-2 — effect class survives wrapping
- Open path: registry gate on `ExternalMutation` is bypassed by a catalog wrapper
  classed `database_mutation`.
- Fix: one effect-class vocabulary end-to-end; the outbound/send gate and the
  catalog read the same classification. MailOps send/queue lands on this same gate.

### P0-3 — autonomy transitions need a human
- Open path: `hitl_scheduler.rs:39` (`CONSECUTIVE_FLIP_THRESHOLD=3`),
  `apply_learning_tx` `:989-1000`, `record_override` gated by `SCOPE_POLICY` only
  (`:408-415`), unsigned overrides default (`:493`).
- Fix: `record_override` requires a human signature; learned flips only *propose*
  an autonomy change that a human approves. No agent-written ask→auto.

### P0-4 — reviewed instruction plane
- Open path: `agents.rs:2218-2226` (overlay classified by `actor` or `meta.kind`),
  `:2484-2509` (renders raw, no promote check, no fence); generic note POST stores
  caller `meta` (`http_tasks.rs:916`).
- Fix: overlay renderer reads only promoted rows from an append-only overlay
  event table; the generic note route rejects reserved `actor`/`meta.kind`.

### P0-5 — one cancellation tree
- Open path: `cancel_requested_at` is read by the native heartbeat
  (`http_worker.rs:346,2393-2477`) and background jobs, not by `agent_chat_*`,
  `vendor_cli_lane`, `coding_worker_adapter`, or `external_adapter`.
- Fix: one company-rooted cancellation tree; every lane registers;
  `stop(company)` cancels the tree in one transaction and writes one receipt.

## Branch consolidation (do once, before merging anything)

The fixes for these P0s already exist as **43 unmerged branches with duplicate
fixes per finding** (`REPO_STRUCTURE_REVIEW_2026-10-01`, finding N3). Whichever
lineage merges first makes the others conflict. Pick one lineage per finding:

| Finding | Winning lineage |
| --- | --- |
| C2 (red CI gates) | `fix/red-ci-gates` |
| C1 / C10-CLI (cli-proxy bearer) | `fix/cli-human-grants` |
| P0-1 human-only deciders | `fix/cos-delta-p0s` (migration `20261001100000`, triggers on 11 tables) — UNVERIFIED, needs compile |
| P0-4 overlay fence | `fix/cos-review-gaps-2026-10-01` (`4ecfee1f`, "render only promoted harness overlays") — UNVERIFIED |
| Integration base | `fix/cos-review-gaps-2026-10-01` |

Delete the losers (`fix/ledger-roles-linked-sequence`, the two source-watch
branches, duplicate `review-p0s`/`infra-review-p0s`). Freeze new `fix/*` branches.

**Merge order:** gates → authority → features, each merged compiled and
gate-green on its own. `releaseGate` stays `blocked` through the whole sequence.

## Parallel (only while it does not delay P0s)

- Freeze new harness adapters. Do not market "works in any harness" until the
  executor token (N1), model-named sandbox root (N2), tenant-blind executor (N4),
  and fifth approval store (N10) are gone.
- Delete/quarantine dead weight (`session_kernel` 0 callers, `ledger_checkpoints`
  dead, label-only features) after P0-1…5 close.

## Done so far

- MailOps source versioned (`c783d94`) and pinned as an external integration
  (`external_integrations/velora-mailops/`).
- MailOps outbound gateway client written and self-checked (`be81498`), targeting
  the same `gateway/outbox` + `tool-call-approvals/decision` path as P0-1/P0-2.
