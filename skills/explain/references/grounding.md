# Evidence Grounding

Write `$EXPLAIN_RUN_DIR/evidence.md` before composing. Keep it factual and compact enough to audit. Separate observations, inferences, and unresolved claims.

The evidence file should state:

- resolved input shape, subject, audience, and date/window;
- sources inspected, including commit SHAs and repo-relative `file:line` pointers;
- observed facts;
- interpretations that remain inferential; and
- unavailable sources or unresolved ambiguity.

## Concept

For a repository concept, locate the smallest authoritative slice: active instructions, public interface, implementation, call sites, tests, and canonical docs. Prefer `rg` and targeted reads. Do not inventory the whole repository.

For an external concept, use current primary sources when available. If no web/research capability is reachable, model knowledge may be used only with the visible label: **Unverified — from model knowledge, not checked against current sources**.

## Diff

Resolve the named ref or range without substituting silently. Gather:

- the exact diff and stat summary;
- touched implementation and tests;
- call sites or interfaces whose behavior changed;
- motivating plan, issue, or solution docs when present; and
- verification evidence recorded with the change, clearly distinguished from checks run in the current session.

Do not infer intent only from filenames or commit messages when the diff provides stronger evidence. If the range is empty, name what it resolved to and ask before using the working tree or last commit. Keep all interpretation private until the check-in decision is settled.

## Recap

Resolve the time window first. The evidence pass should examine relevant branches and paths without assuming the current branch contains all activity. Gather date-ordered commits, authors, touched areas, PRs only when a PR interface is reachable, and nearby plan/solution documents that explain why the work mattered.

When host policy permits focused delegation, a bounded extraction scout may gather and quote this evidence. Otherwise run the extraction inline. In either case, finish `evidence.md` before forming or narrating a summary.

An empty window is an honest result: report it, offer to widen the window, and do not generate an explainer.

For large windows, identify a few threads that changed how the project works and preserve the rest as a compact roll-up. State what was set aside; do not imply the selected timeline is exhaustive.

## Idea

Treat the user’s idea as the premise, not a request to brainstorm. Explain:

- how it would work;
- what it implies;
- relevant constraints and boundaries;
- trade-offs inherent in the premise; and
- which claims come from the user versus repository or external evidence.

Ground in the repository only when the idea explicitly touches it. Do not scope the project, generate alternatives, or rank options.

## Evidence discipline

- A current-session check may be described as passed only when its output supports that claim.
- Historical claims from commits or docs remain historical evidence, not current verification.
- An inaccessible PR, issue, or external page is unavailable—not a license to guess from branch names.
- When evidence supports multiple explanations, show the ambiguity rather than forcing one cause.
