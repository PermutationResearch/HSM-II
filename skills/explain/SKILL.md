---
name: explain
description: Create a durable, evidence-grounded teaching artifact when the user wants to deeply understand a substantial concept, code change or diff, fixed idea, or window of recent work. Produces self-contained HTML by default and can add an opt-in active-recall check-in. Do not use for ordinary Q&A, operational diagnosis, terse status updates, adoption verdicts, or repository documentation.
license: MIT
metadata:
  category: teaching
  version: "0.1.0"
  upstream: "EveryInc/compound-engineering-plugin ce-explain"
  eval_fixture: "evals/routing.json"
---

# Explain

Teach one substantial thing well and leave the user with an artifact they can keep. The artifact is for human understanding, not a status report, plan, verdict, or canonical repository memory.

Diff and recap modes require git. A browser is optional.

## Done

A run is done when:

- the request is classified as `concept`, `diff`, `idea`, or `recap`;
- claims are grounded to the degree the subject permits, with uncertainty visible;
- one self-contained explainer is written before any destination decision;
- the user has seen a concise summary and the artifact path;
- any check-in the user explicitly accepted is completed and corrected; and
- the chosen destination is honored, or the temporary location is reported honestly.

An operational question answered directly in chat, an empty recap window, or a bare invocation the user does not complete may correctly end without an artifact.

## Workflow

### 1. Classify before gathering

Read [references/intake.md](references/intake.md). Resolve the input shape, output format, subject, and audience before searching the repository.

A bare invocation asks one question: “What should I explain?” Mention that a recent-work recap is also available. Do not invent a subject.

If the operational-question gate applies, answer directly in chat. Offer a durable explainer only when a real concept sits behind the question.

### 2. Create the run directory

Resolve the repository root with `git rev-parse --show-toplevel` when inside a repository and keep it as `$REPO_ROOT`. Create a private scratch directory with `mktemp -d "${TMPDIR:-/tmp}/hsm-explain.XXXXXX"`, then `chmod 700` it. Keep its absolute path as `$EXPLAIN_RUN_DIR` for the run; do not reuse `$HOME`, `$CODEX_HOME`, or another common environment variable.

The canonical artifact is `$EXPLAIN_RUN_DIR/explainer.html`, or `explainer.md` for `output:md`. Evidence belongs beside it as `$EXPLAIN_RUN_DIR/evidence.md`. The scratch directory is temporary until the user chooses a durable destination.

### 3. Ground before interpreting

Read [references/grounding.md](references/grounding.md), then gather evidence for only the resolved input shape. Write `evidence.md` before composing the explainer.

Do not narrate a diff or recap while gathering it. In diff mode, premature interpretation ruins the optional predict-then-reveal check-in. In recap mode, an early summary can seed the wrong branch or activity model.

If a requested diff resolves to no change, or a named repository subject does not exist, say exactly what resolved and ask before substituting the working tree, last commit, or an adjacent subject. In a non-interactive run, a substitution is allowed only when its use is prominent in the artifact’s `Subject`.

### 4. Offer active recall only when warranted

Read [references/check-in.md](references/check-in.md). When retention is genuinely the point, offer exactly:

1. **Just the explainer (Recommended)**
2. **Quiz me**

Skip the offer for routine recaps, small mechanical diffs, skim requests, or artifacts rendered for another reader unless the user asks to be quizzed.

In diff mode, reveal no interpretation before a requested prediction. This ordering is a hard constraint.

### 5. Compose and validate

Read [references/rendering.md](references/rendering.md) only when ready to compose. Use the existing `agent_tools/visual-explainer/` templates and CSS references for layout ideas when available, but follow this skill’s stricter offline and metadata invariants.

Write the artifact to the canonical run path. Then run:

```bash
python3 "$REPO_ROOT/skills/explain/scripts/validate_artifact.py" "$EXPLAIN_RUN_DIR/explainer.html"
```

Use the markdown path instead when requested. Fix every reported invariant before presenting the artifact. Show the artifact through the host’s file/browser surface when available and give the absolute path plus a short, outcome-led summary.

### 6. Complete an accepted check-in

For concepts, ideas, and dense recaps, exercises come after the artifact and are asked one at a time in chat. For diffs, compare the user’s earlier prediction with the evidence in the reveal. Name what was right, missed, and mistaken without turning the correction into a lecture.

### 7. Settle the destination

Offer a durable local destination and “Leave it in the temporary run directory.” For repository-grounded material, a descriptive path under `docs/explainers/` is a useful suggestion, not an automatic write. Copy only after the user chooses a path.

If the user explicitly asks to publish or send the artifact elsewhere, use only a capability present in the current session and follow its authorization/consent rules. Never publish headlessly. Warn before any public destination that the page may be indexed, crawled, copied, or archived, and obtain explicit confirmation after that warning.

## Boundaries

- **Not ordinary Q&A:** answer a quick “why?” or configuration question directly.
- **Not a status update:** a recap teaches what happened and why; it does not become a terse standup blurb.
- **Not a verdict:** explain an option’s mechanics and trade-offs without deciding whether to adopt it.
- **Not ideation:** treat an idea as the premise; do not expand or rank alternatives.
- **Not repository memory:** if the result should govern future agent work, use the repo’s documentation or memory workflow separately and only with authorization.
- **No fabricated grounding:** distinguish source-backed claims, inference, and unverified model knowledge.

## Provenance

This skill adapts the evidence-first teaching workflow from Every’s MIT-licensed [`ce-explain`](https://github.com/EveryInc/compound-engineering-plugin/tree/main/skills/ce-explain) and composes it with HSM-II’s existing visual-explainer conventions. See `LICENSE` in this skill directory.
