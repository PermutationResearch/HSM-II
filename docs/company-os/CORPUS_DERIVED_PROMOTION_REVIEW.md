# Corpus-derived promotion review

Status: **reviewed promotion complete**. The two portable skill candidates and
five operator-documentation scopes were promoted on 2026-08-23. After two
realistic forward-use cases passed, the two skills were also promoted through
the governed tenant `company_skills` API. No tenant memory was promoted.

This review consolidates the 75 non-eval candidates in
`config/company-os-quality-pack.v1.json`. The six eval candidates are handled
separately and have already been executed through Company OS. Frequency is
evidence of recurrence, not evidence that a candidate is correct or current.

Every promotion still requires:

1. human review;
2. a current authority and applicability check;
3. a focused eval, smoke, or contract test;
4. a reviewed diff;
5. a promotion receipt and rollback plan.

## Memory consolidation

The 25 raw memory proposals reduced to ten durable repo-memory dispositions on
2026-08-23. They live under
`life/projects/company-os-corpus-quality/items.yaml`; these are source-linked
PARA facts, not Company OS tenant-memory writes.

| Candidate | Source disposition | Proposed durable home |
| --- | --- | --- |
| Verification efficiency | Keep “do not repeat already-green gates without relevant edits”; remove one-run details. | Agent verification guidance |
| Requirement-by-requirement closure evidence | Keep as a general completion rule, scoped to affected layers rather than every possible layer. | Agent verification guidance |
| Canonical settlement before completion | Keep the close-outbox/trusted-settlement invariant with its Company OS runtime scope. | Company OS runtime documentation/tests |
| Governed tenant-scoped effects | Merge the repeated no-direct-Postgres/no-ambient-credential/no-parallel-settlement variants into one policy. | Company OS extension/runtime policy |
| Break-glass reconciliation | Keep only as a reconciler-module invariant: authenticate, resolve tenant, pass token ID, preserve replay/feedback. | Reconciler documentation/tests |
| Canonical invocation digest | Keep: hash the exact canonical payload that is executed. | Runtime integrity policy/tests |
| Conservative effect ceilings | Keep: authority in one mutation domain does not imply another. | Policy/authorization documentation/tests |
| Shared-tree and resource safety | Merge dirty-tree preservation with non-destructive resource handling; remove the transient 1.2 GiB figure. | Root agent instructions (already substantially present) |
| Dependency licensing decision | Keep FrankenSQLite quarantine/reconsideration criteria only after rechecking the current upstream license and revision. | Dependency decision record or focused dependency guide |
| Independent security review gate | Keep only for security-sensitive release criteria; do not impose it on ordinary edits. | Security release checklist |

Nine dispositions are backed by current authoritative instructions or Company
OS contracts. The FrankenSQLite item is stored only as a deferral: no current
license or dependency decision is claimed until the exact upstream revision
and rider are rechecked.

Rejected or rerouted memory candidates:

- “Console and model surfaces must both use v2” is migration-specific and needs
  a current spec before reuse.
- “Requires nightly Rust” lacks the dependency name and is not durable alone.
- The Mermaid `classDef` formatting tip belongs in documentation, not memory.
- The Beads mutation rule is already canonical in `AGENTS.md` and should not be
  duplicated in tenant memory.
- The broad all-smokes/all-builds checklist is too wide for ordinary work; use
  it only when a release specification explicitly requires those layers.

## Skill consolidation

The 25 observed tool n-grams are six workflow families, not 25 skills. Existing
capabilities reduce the number of genuinely new skill drafts to two.

| Workflow family | Review decision | Reason |
| --- | --- | --- |
| Browser verification loop | **Promoted as portable repo skill** | Existing browser skills cover connection and control, but not the DOM/state plus visual-evidence completion loop. |
| Edit-to-preview workflow | **Promoted as portable repo skill** | Adds the missing bridge from a source edit to a running, route-specific behavioral proof. |
| Task lifecycle discipline | **Resolved in Company OS operating contract** | Task creation, evidence updates, review, and settlement are already ledger-owned behavior in `company-os-closed-loops`. |
| Patch-review loop | **Merged into root coding guidance** | `AGENTS.md` now requires scoped diff inspection before and after corrective patches; this is an invariant, not a separately routable capability. |
| Tool discovery workflow | **Resolved as duplicate** | The root skill rules already require tool search followed by reading the selected contract. |
| Goal-aware implementation loop | **Resolved in `codex-goal-loop`** | The existing skill already covers persistent goal state, checkpoints, verification, and completion audits. |

The reviewed source drafts remain under
`docs/company-os/corpus-derived-skill-drafts/` for provenance. Their installed
portable forms are `skills/browser-verification-loop/SKILL.md` and
`skills/edit-to-preview-workflow/SKILL.md`. Both pass the Skill Creator
validator and appear in HSM-II's own strict skill catalog.

Forward-use evidence is retained in
`docs/company-os/proofs/corpus-derived-skills-forward-use.v1.json`. The browser
case verified the live quality workspace through semantic state, rendered
pixels, and zero browser errors. The edit-to-preview case changed an isolated
frontend fixture, started its preview, exercised the new interaction, and
verified the changed semantic and visual state with zero browser errors.

The live tenant contracts validated before persistence and were then inserted
through the governed immutable `PUT` path:

| Skill | Version | Content digest | System receipt |
| --- | --- | --- | --- |
| `browser-verification-loop` | `1.0.0` | `68ec5c40ae100c3d6ad570c633dcf725b5597c1cb29e7788116e1f799eba649c` | `6c13cedb-abd8-4ea1-b91d-d5abc5a49892` |
| `edit-to-preview-workflow` | `1.0.0` | `51f9ece85c45948d3a2995ee3d524d764e8969aa4a057e07d98205998eb84d84` | `d59a65cf-9538-475c-b27e-e021e43ec4fe` |

Independent API readback returned exactly two promoted runtime rows and two
`company_skill_upserted` receipts with `origin=system` and governance scope
`company_os:tools`. Rollback uses the governed lifecycle endpoint to disable,
quarantine, or retire a row; direct PostgreSQL mutation is not a rollback path.
This reviewed direct promotion does not claim the automatic trace-to-skill
threshold of three distinct tasks plus an independent verifier.

## Documentation consolidation

The 25 command-frequency proposals reduced to five useful guides and were
promoted after checking current scripts, CLI help, and package manifests:

1. [`GOVERNED_BEADS_OPERATIONS.md`](./GOVERNED_BEADS_OPERATIONS.md) — read
   commands, governed mutations, closure gates, and verification.
2. [`RELIABLE_RUST_VERIFICATION.md`](./RELIABLE_RUST_VERIFICATION.md) — the
   reliable wrapper, formatting, focused tests, and exceptional cleanup.
3. [`AGENT_CONTEXT_AND_RED_SQUIGGLIES.md`](./AGENT_CONTEXT_AND_RED_SQUIGGLIES.md)
   — warning meanings plus shared-tree attribution.
4. [`FRONTEND_BUILD_AND_PREVIEW.md`](./FRONTEND_BUILD_AND_PREVIEW.md) —
   package-specific build, test, preview, and behavioral proof commands.
5. [`SAFE_LOCAL_POSTGRES_DIAGNOSTICS.md`](./SAFE_LOCAL_POSTGRES_DIAGNOSTICS.md)
   — credential-safe, read-only-first local diagnosis with no alternate
   settlement lane.

Rejected as standalone documentation: `ps` variants, `curl /dev/null`, fixed
`sleep 45/90`, redirection fragments, `chmod +x`, and `set source`. These are
generic shell behavior or parser noise; any useful principle belongs inside a
larger troubleshooting guide.

## Eval status

The six synthetic failure classes remain separate executable cases. Their
Company OS run finalized 6/6 with exact Ox Alpha binding, one LLM call per case,
zero tools, and a mode-0600 manual audit. Passing those cases does not approve
the memory, skill, or documentation promotions above.

## Next review gate

The proposal-consolidation promotions are complete at both the portable repo
layer and the governed tenant layer. A future content change must use a new
immutable version, fresh forward evidence, focused regression checks, and a new
governance receipt. Training-dataset preparation remains separately gated and
is not implied by skill promotion.
