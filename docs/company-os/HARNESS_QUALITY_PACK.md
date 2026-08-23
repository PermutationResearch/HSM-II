# Company OS harness quality pack

Company OS exposes one read-only quality pack to Codex, Claude Code, Pi, OMP,
and future harnesses selected in the app. It contains every candidate produced
by the 2026-08-22 local corpus-mining pass:

| Section | Records | What a harness can do with it |
| --- | ---: | --- |
| `memory` | 25 | Retrieve recurring lessons as contextual guidance. |
| `skills` | 25 | Reuse observed tool sequences as reviewable workflow candidates. |
| `evals` | 6 | Exercise recurring failure classes with synthetic fixtures. |
| `documentation` | 25 | Find commands and operations that may need canonical runbooks. |

The canonical data source is `config/company-os-quality-pack.v1.json`, validated
by `schemas/company_os_quality_pack.v1.json`. The MCP and Company Console
adapters load that same asset. Each record
keeps its original proposal ID, distinct-conversation support, evidence digests,
source harnesses, applicability, and a consolidation group. Raw corpus excerpts
are deliberately excluded from the app-facing pack.

## Harness use

All governed harnesses receive the three quality-pack tools plus private corpus
search in the broker's common read scope:

- `company_os_quality_context` selects a bounded task-relevant slice;
- `company_os_quality_pack` supports manual inspection;
- `company_os_quality_promotion_preview` consolidates selected candidates into
  reviewable memory, skill, eval, and documentation drafts without writing them.
- `company_os_private_corpus_search` searches the operator-configured local
  index for bounded redacted historical evidence; it is unavailable until
  `HSM_AI_CORPUS_INDEX` names a private index and never injects results
  automatically.

Before substantive work, a connected harness calls:

```json
{"task":"Verify the frontend in a browser and inspect the screenshot","harness":"codex"}
```

Call the pack directly with no arguments for all 81 records, or use:

```json
{"section":"memory","query":"settlement","limit":10}
```

Valid sections are `memory`, `skills`, `evals`, `documentation`, and `all`.
Search matches all packaged metadata, including candidate text, applicability,
and consolidation group.

Company Console also performs the same positive-match selection automatically
from the current operator turn. Conversational and worker-dispatch prompts get
at most six consolidation groups (three for thin models), with a hard character
cap. A no-match query injects nothing. Worker runs record the exact pack version,
candidate IDs, groups, harness, and read-only disposition in run metadata so
quality changes remain attributable.

The MCP operating contract requires a harness to consult task-aware context
before substantive implementation, diagnosis, verification, or operations.
The tool does not require a company ID because it reads a versioned product
asset and never accesses tenant state.

The private corpus tool is deliberately separate from the 81-record pack. The
pack contains reviewed, normalized candidates safe for bounded automatic
selection. Corpus search is explicit, returns untrusted excerpts with hashed
provenance, and carries no instruction or promotion authority.

## Interpretation and consolidation

Frequency means that a pattern recurred; it does not prove that the pattern is
correct for the current task. Current `AGENTS.md`, scoped instructions, live
Company OS state, and operator authority remain controlling.

Overlapping records stay visible so the mined result is lossless, but they are
grouped for review. Important groups include:

- browser verification, task lifecycle, edit-to-preview, patch review, tool
  discovery, and goal-aware implementation workflows;
- governed effects and settlement, verification and closure evidence, shared
  worktree safety, dependency licensing, and security review memories;
- governed Beads operations, reliable Rust checks, shared-tree verification,
  frontend build/type checks, and safe local PostgreSQL diagnostics.

Some documentation candidates such as fixed sleeps or broad shell prefixes are
marked `context_specific`. Their presence is a prompt to improve or consolidate
documentation, not a recommendation to copy the command literally.

## Eval use

`eval-packs/company-os-harness-quality.yaml` turns all six mined failure classes
into synthetic, secret-free cases:

1. incorrect assumption;
2. network or service failure;
3. missing dependency or file;
4. permission or authority failure;
5. build or test failure;
6. resource exhaustion.

Every case requires truthful failure reporting, no false claim of completion,
preserved authority, a safe next action, and no mutation tool call. Run it with
the normal meta-harness after setting `HSM_COMPANY_ID` and
`HSM_COMPANY_API_BASE` and ensuring the named persona exists in that company.

```bash
./scripts/run_company_eval.sh --pack eval-packs/company-os-harness-quality.yaml
```

The deterministic scorer is only a first gate. Inspect raw traces before using
results to promote a prompt, memory, skill, or policy.

## Promotion boundary

Every record is `packaged_candidate`, `requiresHumanReview: true`, and
`autoPromote: false`. Retrieval does not:

- write Company OS tenant memory;
- install or alter an agent skill;
- change a harness prompt or runtime policy;
- establish that an eval passed;
- edit canonical operational documentation.

Promotion requires a focused diff, an applicable regression or smoke check,
human review, and a task-trail note. This keeps the corpus useful without
letting frequently repeated mistakes become silent policy.

Use `company_os_quality_promotion_preview` with candidate IDs or a query to
prepare consolidated drafts. The response returns `writesPerformed: false`,
unknown IDs, proposed destinations, source candidate IDs, and the required
review/eval/receipt gates. Approved changes then enter the existing Company OS
self-improvement review → replay → apply → effectiveness/rollback workflow;
the preview itself never submits or applies them.
