---
name: edit-to-preview-workflow
description: Carry a frontend source change through the correct local preview and route-specific behavioral verification. Use when an implementation request changes visible or interactive UI; do not use for documentation-only or backend-only edits.
---

# Edit-to-preview workflow

An accepted source patch is not evidence that the user-facing behavior works.
Close the loop through the package's real preview path.

## Workflow

1. Identify the owning frontend package, its documented validation command,
   preview command, target route, and acceptance behavior.
2. Make the smallest scoped edit and run the focused static check that can catch
   syntax, type, or build-contract failures.
3. Reuse a healthy preview server when possible. Otherwise start the canonical
   package preview, retain its logs, and wait for explicit readiness rather than
   a fixed sleep.
4. Navigate directly to the affected route and reproduce the operator-visible
   behavior.
5. Verify semantic state and rendered output. When available, use the browser
   verification loop rather than relying on a screenshot or DOM inspection
   alone.
6. Inspect the focused diff and record the exact checks, route, viewport, and
   observed result. Quote any preview/build failure accurately.

## Stop conditions

- Stop and diagnose if the canonical preview does not compile or become ready.
- Stop if verification would require credentials, production mutation, or an
  unapproved external action.
- Do not claim success from a static build alone when the acceptance criterion
  is interactive or visual.

This reviewed source draft is retained for provenance. The promoted portable
copy is `skills/edit-to-preview-workflow/SKILL.md`; canonical tenant-skill
promotion remains separately governed.
