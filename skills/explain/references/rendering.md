# Artifact Rendering and Delivery

HTML is the default. Markdown is available through `output:md`. Both formats are display-only teaching artifacts and must preserve the same evidence and depth.

## Shared content contract

Lead with something to inspect, chosen by the material:

| Material | Primary visual form |
|---|---|
| Architecture, relationships, boundaries | Inline SVG diagram with labeled connections |
| Code behavior or diff mechanics | Real annotated snippets with the why per hunk |
| Process, lifecycle, state change | Numbered flow or state strip |
| Work recap | Date-ordered timeline with what changed and why it mattered |
| Comparison or trade-off | Two-column contrast followed by a prose synthesis |

Every visual needs an equivalent prose explanation. Lead sections with the point, then mechanism, then caveat. Prefer a dense one-sitting read over an exhaustive dump. Use real code from the evidence when it exists; label invented examples.

Personal artifacts may use second person. Artifacts for another reader use third-person or impersonal language and add only essential orientation.

Include a compact sources/evidence section with repo-relative file links, commit SHAs, or external citations. Clearly mark inference and unavailable sources.

## HTML invariants

- One valid HTML5 file with inline CSS and inline SVG.
- No external resource loads: no remote stylesheets, fonts, images, scripts, frames, media, or form actions. Ordinary citation links are allowed.
- Use system font stacks; no CDN dependency.
- No scripts, forms, click handlers, embedded quiz, or submit affordances.
- Accessible semantic structure, sufficient contrast, visible focus styles for citation links, and no information conveyed by color alone.
- Responsive layout with no clipped code or diagrams; honor `prefers-reduced-motion` if CSS animation is used.
- ASCII-only class names and element IDs.

The visible header must contain exactly these metadata labels:

- `Date`
- `Input shape` with one of `concept`, `diff`, `idea`, `recap`
- `Subject`

Add `Rendered for` only for another reader. Add the visible warning **Unverified — from model knowledge, not checked against current sources** whenever applicable.

The visible footer must say `Composed YYYY-MM-DD by explain`.

The templates under `agent_tools/visual-explainer/` are layout references, not an output contract. In particular, remove their external font/CDN patterns and avoid JavaScript-driven Mermaid or chart rendering. Prefer inline SVG or semantic HTML/CSS.

## Markdown invariants

Use YAML frontmatter with:

```yaml
title: "..."
date: "YYYY-MM-DD"
input_shape: concept
subject: "..."
```

Add `rendered_for` only for another reader and `unverified: true` only when required. Use pure markdown—no embedded HTML. Use Mermaid fences where a diagram materially helps, language-tagged code fences, and repo-relative paths for repository files.

Do not include exercises or quiz answers in either artifact format.

## Validation and delivery

Run `skills/explain/scripts/validate_artifact.py` against the canonical file and fix all errors. The validator checks structural invariants; manually inspect information completeness, evidence fidelity, readability, and whether every visual has a prose equivalent.

Write the canonical artifact to the run directory before asking where to put it. Suggested durable destinations must remain within the user’s authorized scope. For repo-bound material, `docs/explainers/<descriptive-slug>.html` is a reasonable suggestion; do not copy there without the user’s choice.

Public publishing is never inferred. Give the full public-indexing warning and obtain explicit post-warning confirmation before calling any publishing capability.
